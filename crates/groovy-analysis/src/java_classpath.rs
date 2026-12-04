//! Static Java classpath indexing. Class files are parsed as data; no JVM is loaded.
use crate::{
    ExternalMember, ExternalType, ExternalTypeKind, MemberVisibility, Parameter, SymbolKind,
    TypeProvider,
};
use flate2::read::DeflateDecoder;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClasspathDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct JavaClasspathIndex {
    types: HashMap<String, ExternalType>,
    annotations: HashMap<String, Vec<String>>,
    diagnostics: Vec<ClasspathDiagnostic>,
}
impl JavaClasspathIndex {
    /// Materializes a declaration-only Java source file for one requested definition.
    pub fn materialize_definition_stub(
        &self,
        root: &Path,
        declaring_type: &str,
        member_name: &str,
    ) -> Result<Option<(PathBuf, u32)>, String> {
        let Some(ty) = self.types.get(declaring_type) else {
            return Ok(None);
        };
        let mut relative = PathBuf::new();
        for segment in ty.qualified_name.split('.') {
            relative.push(sanitize_path_segment(segment));
        }
        relative.set_extension("java");
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let (source, location) = render_java_stub(ty, path.clone());
        fs::write(&path, source).map_err(|error| error.to_string())?;
        let line = location
            .member_lines
            .get(member_name)
            .copied()
            .unwrap_or(location.type_line);
        Ok(Some((path, line)))
    }

    pub fn diagnostics(&self) -> &[ClasspathDiagnostic] {
        &self.diagnostics
    }
    pub fn types(&self) -> impl Iterator<Item = &ExternalType> {
        self.types.values()
    }
    pub fn annotations(&self, symbol: &str) -> &[String] {
        self.annotations
            .get(symbol)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
    fn insert_class(&mut self, bytes: &[u8], path: &Path) {
        match parse_class(bytes) {
            Ok((ty, annotations)) => {
                self.annotations.extend(annotations);
                self.types.insert(ty.qualified_name.clone(), ty);
            }
            Err(message) => self.diagnostics.push(ClasspathDiagnostic {
                path: path.to_owned(),
                message,
            }),
        }
    }
}
#[derive(Clone, Debug)]
struct JavaStubLocation {
    path: PathBuf,
    type_line: u32,
    member_lines: HashMap<String, u32>,
}

fn sanitize_path_segment(value: &str) -> String {
    let sanitized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '$') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if sanitized.is_empty() {
        "_".to_owned()
    } else {
        sanitized
    }
}

fn java_visibility(visibility: MemberVisibility) -> &'static str {
    match visibility {
        MemberVisibility::Public => "public ",
        MemberVisibility::Protected => "protected ",
        MemberVisibility::Private => "private ",
        MemberVisibility::Package => "",
    }
}

fn render_java_stub(ty: &ExternalType, path: PathBuf) -> (String, JavaStubLocation) {
    let mut lines = Vec::new();
    if let Some((package, _)) = ty.qualified_name.rsplit_once('.') {
        lines.push(format!("package {package};"));
        lines.push(String::new());
    }
    let simple_name = ty
        .qualified_name
        .rsplit('.')
        .next()
        .unwrap_or(&ty.qualified_name);
    let generic_parameters = if ty.type_parameters.is_empty() {
        String::new()
    } else {
        format!("<{}>", ty.type_parameters.join(", "))
    };
    let declaration_kind = match ty.kind {
        ExternalTypeKind::Interface | ExternalTypeKind::Trait => "interface",
        ExternalTypeKind::Annotation => "@interface",
        ExternalTypeKind::Enum => "enum",
        ExternalTypeKind::Class | ExternalTypeKind::Record => "class",
    };
    let mut declaration = format!("public {declaration_kind} {simple_name}{generic_parameters}");
    if matches!(ty.kind, ExternalTypeKind::Class | ExternalTypeKind::Record) {
        if let Some(parent) = ty
            .super_class
            .as_deref()
            .filter(|parent| *parent != "java.lang.Object")
        {
            declaration.push_str(&format!(" extends {parent}"));
        }
    }
    if !ty.interfaces.is_empty() {
        declaration.push_str(
            if matches!(
                ty.kind,
                ExternalTypeKind::Interface | ExternalTypeKind::Trait
            ) {
                " extends "
            } else {
                " implements "
            },
        );
        declaration.push_str(&ty.interfaces.join(", "));
    }
    let type_line = lines.len() as u32;
    lines.push(format!("{declaration} {{"));
    if ty.kind == ExternalTypeKind::Enum {
        lines.push("    ;".to_owned());
    }
    let mut member_lines = HashMap::new();
    for member in &ty.members {
        let line = lines.len() as u32;
        let access = java_visibility(member.visibility);
        let static_modifier = if member.is_static { "static " } else { "" };
        let parameters = member
            .parameters
            .iter()
            .map(|parameter| {
                format!(
                    "{} {}",
                    parameter.type_name.as_deref().unwrap_or("java.lang.Object"),
                    sanitize_path_segment(&parameter.name)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let source_line = match member.kind {
            SymbolKind::Field | SymbolKind::Property => format!(
                "    {access}{static_modifier}{} {};",
                member.type_name.as_deref().unwrap_or("java.lang.Object"),
                member.name
            ),
            SymbolKind::Constructor => format!("    {access}{}({parameters}) {{}}", simple_name),
            _ => {
                let return_type = member.type_name.as_deref().unwrap_or("void");
                if matches!(
                    ty.kind,
                    ExternalTypeKind::Interface
                        | ExternalTypeKind::Trait
                        | ExternalTypeKind::Annotation
                ) {
                    format!(
                        "    {access}{static_modifier}{return_type} {}({parameters});",
                        member.name
                    )
                } else {
                    format!(
                        "    {access}{static_modifier}{return_type} {}({parameters}) {{}}",
                        member.name
                    )
                }
            }
        };
        member_lines.entry(member.name.clone()).or_insert(line);
        lines.push(source_line);
    }
    lines.push("}".to_owned());
    (
        lines.join("\n") + "\n",
        JavaStubLocation {
            path,
            type_line,
            member_lines,
        },
    )
}

impl TypeProvider for JavaClasspathIndex {
    fn find_type(&self, name: &str) -> Vec<ExternalType> {
        if let Some(ty) = self.types.get(name) {
            return vec![ty.clone()];
        }
        self.types
            .values()
            .filter(|ty| ty.qualified_name.rsplit('.').next() == Some(name))
            .cloned()
            .collect()
    }
}

/// Indexes class, jar, and zip entries in classpath order. Later entries replace earlier definitions.
pub fn index_classpath(paths: &[PathBuf], target_release: u16) -> JavaClasspathIndex {
    let mut index = JavaClasspathIndex::default();
    for path in paths {
        let result = (|| -> Result<(), String> {
            let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
            if metadata.len() as u128 > MAX_ARCHIVE_BYTES as u128 {
                return Err("classpath entry exceeds 256 MiB".into());
            }
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            match path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "class" => index.insert_class(&bytes, path),
                "jar" | "zip" => {
                    let entries = read_zip(&bytes)?;
                    let multi_release = entries
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("META-INF/MANIFEST.MF"))
                        .and_then(|(_, data)| std::str::from_utf8(data).ok())
                        .is_some_and(|manifest| {
                            manifest
                                .lines()
                                .any(|line| line.trim().eq_ignore_ascii_case("Multi-Release: true"))
                        });
                    let mut selected: HashMap<String, (u16, Vec<u8>)> = HashMap::new();
                    for (name, data) in entries {
                        if !name.ends_with(".class")
                            || name.ends_with("module-info.class")
                            || (name.starts_with("META-INF/") && !multi_release)
                        {
                            continue;
                        }
                        let (logical, release) = if multi_release {
                            match versioned_entry(&name) {
                                Some((logical, release)) if release <= target_release => {
                                    (logical.to_owned(), release)
                                }
                                Some(_) => continue,
                                None => (name.clone(), 0),
                            }
                        } else {
                            (name.clone(), 0)
                        };
                        let replace = selected
                            .get(&logical)
                            .is_none_or(|(old, _)| release >= *old);
                        if replace {
                            selected.insert(logical, (release, data));
                        }
                    }
                    for (_, (_, data)) in selected {
                        index.insert_class(&data, path);
                    }
                }
                ext => return Err(format!("unsupported classpath entry extension: {ext}")),
            }
            Ok(())
        })();
        if let Err(message) = result {
            index.diagnostics.push(ClasspathDiagnostic {
                path: path.clone(),
                message,
            });
        }
    }
    index
}

fn versioned_entry(name: &str) -> Option<(&str, u16)> {
    let rest = name.strip_prefix("META-INF/versions/")?;
    let (version, logical) = rest.split_once('/')?;
    let release = version.parse().ok()?;
    if release < 9 || logical.is_empty() {
        return None;
    }
    Some((logical, release))
}

fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if bytes.len() < 22 {
        return Err("truncated ZIP archive".into());
    }
    let start = bytes.len().saturating_sub(65_557);
    let eocd = (start..=bytes.len() - 4)
        .rev()
        .find(|&i| u32le(bytes, i) == Some(0x06054b50))
        .ok_or("ZIP end-of-central-directory record not found")?;
    let count = u16le(bytes, eocd + 10).ok_or("truncated ZIP directory")? as usize;
    let directory_size = u32le(bytes, eocd + 12).ok_or("truncated ZIP directory")? as usize;
    let directory_offset = u32le(bytes, eocd + 16).ok_or("truncated ZIP directory")? as usize;
    if count > MAX_ENTRIES
        || directory_size > bytes.len()
        || directory_offset
            .checked_add(directory_size)
            .is_none_or(|end| end > bytes.len())
    {
        return Err("ZIP directory exceeds safety limits".into());
    }
    if count == u16::MAX as usize || directory_offset == u32::MAX as usize {
        return Err("ZIP64 archives are not supported".into());
    }
    let mut cursor = directory_offset;
    let mut output = Vec::new();
    let mut total = 0usize;
    for _ in 0..count {
        if u32le(bytes, cursor) != Some(0x02014b50) {
            return Err("invalid ZIP central directory entry".into());
        }
        let flags = u16le(bytes, cursor + 8).ok_or("truncated ZIP entry")?;
        let method = u16le(bytes, cursor + 10).ok_or("truncated ZIP entry")?;
        let crc = u32le(bytes, cursor + 16).ok_or("truncated ZIP entry")?;
        let compressed = u32le(bytes, cursor + 20).ok_or("truncated ZIP entry")? as usize;
        let uncompressed = u32le(bytes, cursor + 24).ok_or("truncated ZIP entry")? as usize;
        let name_len = u16le(bytes, cursor + 28).ok_or("truncated ZIP entry")? as usize;
        let extra_len = u16le(bytes, cursor + 30).ok_or("truncated ZIP entry")? as usize;
        let comment_len = u16le(bytes, cursor + 32).ok_or("truncated ZIP entry")? as usize;
        let local = u32le(bytes, cursor + 42).ok_or("truncated ZIP entry")? as usize;
        let end = cursor
            .checked_add(46 + name_len + extra_len + comment_len)
            .ok_or("ZIP offset overflow")?;
        if end > bytes.len() {
            return Err("truncated ZIP central directory".into());
        }
        let name = std::str::from_utf8(&bytes[cursor + 46..cursor + 46 + name_len])
            .map_err(|_| "non-UTF8 ZIP entry name")?
            .to_owned();
        cursor = end;
        if flags & 1 != 0 {
            return Err(format!("encrypted ZIP entry is not supported: {name}"));
        }
        if uncompressed > MAX_ENTRY_BYTES
            || total
                .checked_add(uncompressed)
                .is_none_or(|n| n > MAX_ARCHIVE_BYTES)
        {
            return Err(format!("ZIP entry exceeds decompression limits: {name}"));
        }
        if name.ends_with('/') {
            continue;
        }
        if u32le(bytes, local) != Some(0x04034b50) {
            return Err(format!("invalid local ZIP header: {name}"));
        }
        let local_name = u16le(bytes, local + 26).ok_or("truncated local ZIP header")? as usize;
        let local_extra = u16le(bytes, local + 28).ok_or("truncated local ZIP header")? as usize;
        let data_start = local
            .checked_add(30 + local_name + local_extra)
            .ok_or("ZIP offset overflow")?;
        let data_end = data_start
            .checked_add(compressed)
            .ok_or("ZIP offset overflow")?;
        if data_end > bytes.len() {
            return Err(format!("truncated ZIP data: {name}"));
        }
        let data = match method {
            0 => bytes[data_start..data_end].to_vec(),
            8 => {
                let decoder = DeflateDecoder::new(&bytes[data_start..data_end]);
                let mut output = Vec::with_capacity(uncompressed.min(1024 * 1024));
                decoder
                    .take((MAX_ENTRY_BYTES + 1) as u64)
                    .read_to_end(&mut output)
                    .map_err(|e| format!("invalid deflate stream in {name}: {e}"))?;
                output
            }
            _ => {
                return Err(format!(
                    "unsupported ZIP compression method {method}: {name}"
                ))
            }
        };
        if data.len() != uncompressed {
            return Err(format!("uncompressed size mismatch: {name}"));
        }
        if crc32(&data) != crc {
            return Err(format!("CRC mismatch: {name}"));
        }
        total += data.len();
        output.push((name, data));
    }
    Ok(output)
}
fn u16le(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}
fn u32le(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
        *b.get(i + 2)?,
        *b.get(i + 3)?,
    ]))
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

#[derive(Clone, Debug)]
enum Cp {
    Utf8(String),
    Class(u16),
    Other,
}
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or("class file offset overflow")?;
        let v = self
            .bytes
            .get(self.pos..end)
            .ok_or("truncated class file")?;
        self.pos = end;
        Ok(v)
    }
    fn u1(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u2(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u4(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
}
fn parse_class(bytes: &[u8]) -> Result<(ExternalType, HashMap<String, Vec<String>>), String> {
    let mut r = Reader::new(bytes);
    if r.u4()? != 0xcafebabe {
        return Err("invalid class-file magic".into());
    }
    let minor = r.u2()?;
    let major = r.u2()?;
    if !(45..=70).contains(&major) {
        return Err(format!("unsupported class-file version {major}.{minor}"));
    }
    let count = r.u2()? as usize;
    if count == 0 {
        return Err("invalid constant-pool size".into());
    }
    let mut cp = vec![Cp::Other; count];
    let mut i = 1;
    while i < count {
        let tag = r.u1()?;
        cp[i] = match tag {
            1 => {
                let n = r.u2()? as usize;
                Cp::Utf8(String::from_utf8_lossy(r.take(n)?).into_owned())
            }
            7 => Cp::Class(r.u2()?),
            3 | 4 => {
                r.take(4)?;
                Cp::Other
            }
            5 | 6 => {
                r.take(8)?;
                i += 1;
                Cp::Other
            }
            8 | 16 | 19 | 20 => {
                r.take(2)?;
                Cp::Other
            }
            9 | 10 | 11 | 12 | 17 | 18 => {
                r.take(4)?;
                Cp::Other
            }
            15 => {
                r.take(3)?;
                Cp::Other
            }
            _ => return Err(format!("unknown constant-pool tag {tag}")),
        };
        i += 1;
    }
    let access = r.u2()?;
    let this = r.u2()?;
    let super_index = r.u2()?;
    let name = class_name(&cp, this)?;
    let superclass = if super_index == 0 {
        None
    } else {
        Some(class_name(&cp, super_index)?)
    };
    let interfaces = (0..r.u2()?)
        .map(|_| r.u2().and_then(|n| class_name(&cp, n)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut members = Vec::new();
    let mut annotations = HashMap::new();
    for _ in 0..r.u2()? {
        let (m, a) = parse_member(&mut r, &cp, &name, false)?;
        if let Some(m) = m {
            let key = format!("{name}#{}", m.name);
            members.push(m);
            if !a.is_empty() {
                annotations.insert(key, a);
            }
        }
    }
    for _ in 0..r.u2()? {
        let (m, a) = parse_member(&mut r, &cp, &name, true)?;
        if let Some(m) = m {
            let key = format!("{name}#{}", m.name);
            members.push(m);
            if !a.is_empty() {
                annotations.insert(key, a);
            }
        }
    }
    let mut signature = None;
    let a = parse_attributes(&mut r, &cp, &mut signature)?;
    if !a.is_empty() {
        annotations.insert(name.clone(), a);
    }
    let (type_parameters, signature_super, signature_interfaces) = signature
        .as_deref()
        .filter(|value| *value != "record:")
        .map(parse_class_signature)
        .unwrap_or_default();
    let superclass = signature_super.or(superclass);
    let interfaces = if signature_interfaces.is_empty() {
        interfaces
    } else {
        signature_interfaces
    };
    let kind = if access & 0x2000 != 0 {
        ExternalTypeKind::Annotation
    } else if access & 0x0200 != 0 {
        ExternalTypeKind::Interface
    } else if access & 0x4000 != 0 {
        ExternalTypeKind::Enum
    } else if signature.as_deref().is_some_and(|s| s == "record:") {
        ExternalTypeKind::Record
    } else {
        ExternalTypeKind::Class
    };
    Ok((
        ExternalType {
            qualified_name: name,
            kind,
            super_class: superclass,
            interfaces,
            type_parameters,
            members,
        },
        annotations,
    ))
}
fn cp_utf8(cp: &[Cp], i: u16) -> Result<&str, String> {
    match cp.get(i as usize) {
        Some(Cp::Utf8(s)) => Ok(s),
        _ => Err(format!("invalid UTF8 constant-pool reference {i}")),
    }
}
fn class_name(cp: &[Cp], i: u16) -> Result<String, String> {
    match cp.get(i as usize) {
        Some(Cp::Class(n)) => Ok(cp_utf8(cp, *n)?.replace('/', ".")),
        _ => Err(format!("invalid class constant-pool reference {i}")),
    }
}
fn parse_member(
    r: &mut Reader<'_>,
    cp: &[Cp],
    owner: &str,
    method: bool,
) -> Result<(Option<ExternalMember>, Vec<String>), String> {
    let access = r.u2()?;
    let name = cp_utf8(cp, r.u2()?)?.to_owned();
    let desc = cp_utf8(cp, r.u2()?)?.to_owned();
    let mut sig = None;
    let annotations = parse_attributes(r, cp, &mut sig)?;
    let visibility = if access & 1 != 0 {
        MemberVisibility::Public
    } else if access & 4 != 0 {
        MemberVisibility::Protected
    } else if access & 2 != 0 {
        MemberVisibility::Private
    } else {
        MemberVisibility::Package
    };
    let is_static = access & 8 != 0;
    if method {
        let (mut params, mut ret) = parse_method_descriptor(&desc)?;
        let constructor = name == "<init>";
        if let Some(generic) = sig.as_deref().and_then(parse_method_signature) {
            for (parameter, generic_type) in params.iter_mut().zip(generic.0) {
                parameter.type_name = Some(generic_type);
            }
            if generic.1.as_deref() != Some("void") {
                ret = generic.1;
            }
        }
        let signature = sig.unwrap_or(desc);
        Ok((
            Some(ExternalMember {
                name: if constructor {
                    owner.rsplit('.').next().unwrap_or(owner).into()
                } else {
                    name
                },
                kind: if constructor {
                    SymbolKind::Constructor
                } else {
                    SymbolKind::Method
                },
                declaring_type: owner.into(),
                type_name: if constructor { Some(owner.into()) } else { ret },
                signature: Some(signature),
                parameters: params,
                visibility,
                is_static,
            }),
            annotations,
        ))
    } else {
        let type_name = sig
            .as_deref()
            .and_then(parse_field_signature)
            .or_else(|| parse_field_descriptor(&desc).ok());
        Ok((
            Some(ExternalMember {
                name,
                kind: SymbolKind::Field,
                declaring_type: owner.into(),
                type_name,
                signature: sig,
                parameters: Vec::new(),
                visibility,
                is_static,
            }),
            annotations,
        ))
    }
}
fn parse_attributes(
    r: &mut Reader<'_>,
    cp: &[Cp],
    signature: &mut Option<String>,
) -> Result<Vec<String>, String> {
    let count = r.u2()?;
    let mut annotations = Vec::new();
    for _ in 0..count {
        let name = cp_utf8(cp, r.u2()?)?.to_owned();
        let len = r.u4()? as usize;
        let data = r.take(len)?;
        let mut a = Reader::new(data);
        match name.as_str() {
            "Signature" if len == 2 => *signature = Some(cp_utf8(cp, a.u2()?)?.to_owned()),
            "RuntimeVisibleAnnotations" | "RuntimeInvisibleAnnotations" => {
                for _ in 0..a.u2()? {
                    annotations.push(parse_annotation(&mut a, cp)?);
                }
            }
            "Record" => *signature = Some("record:".into()),
            _ => {}
        }
    }
    Ok(annotations)
}
fn parse_annotation(r: &mut Reader<'_>, cp: &[Cp]) -> Result<String, String> {
    let ty = cp_utf8(cp, r.u2()?)?.to_owned();
    for _ in 0..r.u2()? {
        r.u2()?;
        skip_element_value(r)?;
    }
    Ok(descriptor_type(&ty))
}
fn skip_element_value(r: &mut Reader<'_>) -> Result<(), String> {
    match r.u1()? as char {
        'B' | 'C' | 'D' | 'F' | 'I' | 'J' | 'S' | 'Z' | 's' | 'c' => {
            r.take(2)?;
        }
        'e' => {
            r.take(4)?;
        }
        '@' => {
            r.take(2)?;
            for _ in 0..r.u2()? {
                r.take(2)?;
                skip_element_value(r)?;
            }
        }
        '[' => {
            for _ in 0..r.u2()? {
                skip_element_value(r)?;
            }
        }
        _ => return Err("invalid annotation element value".into()),
    }
    Ok(())
}
fn parse_type_parameters(bytes: &[u8], i: &mut usize) -> Vec<String> {
    if bytes.get(*i) != Some(&b'<') {
        return Vec::new();
    }
    *i += 1;
    let mut names = Vec::new();
    while *i < bytes.len() && bytes[*i] != b'>' {
        let start = *i;
        while *i < bytes.len() && bytes[*i] != b':' && bytes[*i] != b'>' {
            *i += 1;
        }
        if *i == start || *i >= bytes.len() || bytes[*i] == b'>' {
            break;
        }
        names.push(String::from_utf8_lossy(&bytes[start..*i]).into_owned());
        while *i < bytes.len() && bytes[*i] == b':' {
            *i += 1;
            if *i < bytes.len() && bytes[*i] != b':' && bytes[*i] != b'>' {
                skip_signature_type(bytes, i);
            }
        }
    }
    if bytes.get(*i) == Some(&b'>') {
        *i += 1;
    }
    names
}

fn parse_class_signature(signature: &str) -> (Vec<String>, Option<String>, Vec<String>) {
    let bytes = signature.as_bytes();
    let mut i = 0;
    let parameters = parse_type_parameters(bytes, &mut i);
    let superclass = parse_signature_type(bytes, &mut i);
    let mut interfaces = Vec::new();
    while i < bytes.len() {
        if let Some(interface) = parse_signature_type(bytes, &mut i) {
            interfaces.push(interface);
        } else {
            break;
        }
    }
    (parameters, superclass, interfaces)
}

fn parse_field_signature(signature: &str) -> Option<String> {
    parse_signature_type(signature.as_bytes(), &mut 0)
}

fn parse_method_signature(signature: &str) -> Option<(Vec<String>, Option<String>)> {
    let bytes = signature.as_bytes();
    let mut i = 0;
    let _type_parameters = parse_type_parameters(bytes, &mut i);
    if bytes.get(i) != Some(&b'(') {
        return None;
    }
    i += 1;
    let mut parameters = Vec::new();
    while i < bytes.len() && bytes[i] != b')' {
        parameters.push(parse_signature_type(bytes, &mut i)?);
    }
    if bytes.get(i) != Some(&b')') {
        return None;
    }
    i += 1;
    let return_type = parse_signature_type(bytes, &mut i)?;
    Some((parameters, Some(return_type)))
}

fn parse_signature_type(bytes: &[u8], i: &mut usize) -> Option<String> {
    let marker = *bytes.get(*i)?;
    *i += 1;
    match marker {
        b'[' => Some(format!("{}[]", parse_signature_type(bytes, i)?)),
        b'T' => {
            let start = *i;
            while bytes.get(*i).is_some_and(|byte| *byte != b';') {
                *i += 1;
            }
            if bytes.get(*i) != Some(&b';') {
                return None;
            }
            let name = String::from_utf8_lossy(&bytes[start..*i]).into_owned();
            *i += 1;
            Some(name)
        }
        b'L' => {
            let mut name = String::new();
            while *i < bytes.len() {
                match bytes[*i] {
                    b';' => {
                        *i += 1;
                        break;
                    }
                    b'<' => {
                        *i += 1;
                        let mut arguments = Vec::new();
                        while *i < bytes.len() && bytes[*i] != b'>' {
                            if bytes[*i] == b'*' {
                                arguments.push("?".to_owned());
                                *i += 1;
                                continue;
                            }
                            let variance = match bytes[*i] {
                                b'+' => {
                                    *i += 1;
                                    "? extends "
                                }
                                b'-' => {
                                    *i += 1;
                                    "? super "
                                }
                                _ => "",
                            };
                            arguments.push(format!(
                                "{}{}",
                                variance,
                                parse_signature_type(bytes, i)?
                            ));
                        }
                        if bytes.get(*i) != Some(&b'>') {
                            return None;
                        }
                        *i += 1;
                        name.push('<');
                        name.push_str(&arguments.join(", "));
                        name.push('>');
                    }
                    b'.' => {
                        name.push(char::from(36));
                        *i += 1;
                    }
                    byte => {
                        name.push(if byte == b'/' { '.' } else { byte as char });
                        *i += 1;
                    }
                }
            }
            Some(name)
        }
        b'B' => Some("byte".into()),
        b'C' => Some("char".into()),
        b'D' => Some("double".into()),
        b'F' => Some("float".into()),
        b'I' => Some("int".into()),
        b'J' => Some("long".into()),
        b'S' => Some("short".into()),
        b'Z' => Some("boolean".into()),
        b'V' => Some("void".into()),
        _ => None,
    }
}
fn skip_signature_type(bytes: &[u8], i: &mut usize) {
    match bytes.get(*i).copied() {
        Some(b'[') => {
            *i += 1;
            skip_signature_type(bytes, i);
        }
        Some(b'T') => {
            *i += 1;
            while bytes.get(*i).is_some_and(|b| *b != b';') {
                *i += 1;
            }
            *i = (*i + 1).min(bytes.len());
        }
        Some(b'L') => {
            *i += 1;
            while *i < bytes.len() {
                match bytes[*i] {
                    b'<' => {
                        *i += 1;
                        while *i < bytes.len() && bytes[*i] != b'>' {
                            if bytes[*i] == b'*' {
                                *i += 1;
                            } else {
                                if matches!(bytes[*i], b'+' | b'-') {
                                    *i += 1;
                                }
                                skip_signature_type(bytes, i);
                            }
                        }
                        *i = (*i + 1).min(bytes.len());
                    }
                    b';' => {
                        *i += 1;
                        break;
                    }
                    _ => *i += 1,
                }
            }
        }
        Some(_) => *i += 1,
        None => {}
    }
}
fn parse_method_descriptor(s: &str) -> Result<(Vec<Parameter>, Option<String>), String> {
    let b = s.as_bytes();
    if b.first() != Some(&b'(') {
        return Err("invalid method descriptor".into());
    }
    let mut i = 1;
    let mut args = Vec::new();
    while *b.get(i).ok_or("truncated method descriptor")? != b')' {
        let ty = descriptor_at(b, &mut i)?;
        args.push(Parameter {
            name: format!("arg{}", args.len()),
            type_name: Some(ty),
            required: true,
            varargs: false,
        });
    }
    i += 1;
    let ret = descriptor_at(b, &mut i)?;
    if i != b.len() {
        return Err("trailing method descriptor bytes".into());
    }
    Ok((args, if ret == "void" { None } else { Some(ret) }))
}
fn parse_field_descriptor(s: &str) -> Result<String, String> {
    let mut i = 0;
    let ty = descriptor_at(s.as_bytes(), &mut i)?;
    if i != s.len() {
        return Err("invalid field descriptor".into());
    }
    Ok(ty)
}
fn descriptor_at(b: &[u8], i: &mut usize) -> Result<String, String> {
    let mut arrays = 0;
    while b.get(*i) == Some(&b'[') {
        arrays += 1;
        *i += 1;
    }
    let c = *b.get(*i).ok_or("truncated descriptor")?;
    *i += 1;
    let base = match c {
        b'B' => "byte".into(),
        b'C' => "char".into(),
        b'D' => "double".into(),
        b'F' => "float".into(),
        b'I' => "int".into(),
        b'J' => "long".into(),
        b'S' => "short".into(),
        b'Z' => "boolean".into(),
        b'V' => "void".into(),
        b'L' => {
            let start = *i;
            while b.get(*i).is_some_and(|c| *c != b';') {
                *i += 1;
            }
            if b.get(*i) != Some(&b';') {
                return Err("unterminated object descriptor".into());
            }
            let s = std::str::from_utf8(&b[start..*i])
                .map_err(|_| "invalid descriptor UTF8")?
                .replace('/', ".");
            *i += 1;
            s
        }
        _ => return Err("unknown descriptor type".into()),
    };
    Ok(format!("{}{}", base, "[]".repeat(arrays)))
}
fn descriptor_type(s: &str) -> String {
    parse_field_descriptor(s).unwrap_or_else(|_| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    fn u16be(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    fn u32be(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    fn cp_utf8(bytes: &mut Vec<u8>, value: &str) {
        bytes.push(1);
        u16be(bytes, value.len() as u16);
        bytes.extend_from_slice(value.as_bytes());
    }
    fn fixture_class() -> Vec<u8> {
        let mut bytes = Vec::new();
        u32be(&mut bytes, 0xcafebabe);
        u16be(&mut bytes, 0);
        u16be(&mut bytes, 61);
        u16be(&mut bytes, 19);
        cp_utf8(&mut bytes, "demo/Widget"); // 1
        bytes.push(7);
        u16be(&mut bytes, 1); // 2
        cp_utf8(&mut bytes, "demo/Base"); // 3
        bytes.push(7);
        u16be(&mut bytes, 3); // 4
        cp_utf8(&mut bytes, "java/lang/Object"); // 5
        bytes.push(7);
        u16be(&mut bytes, 5); // 6
        cp_utf8(&mut bytes, "items"); // 7
        cp_utf8(&mut bytes, "Ljava/util/List;"); // 8
        cp_utf8(&mut bytes, "run"); // 9
        cp_utf8(&mut bytes, "(I)V"); // 10
        cp_utf8(&mut bytes, "(Ljava/lang/String;)V"); // 11
        cp_utf8(&mut bytes, "Signature"); // 12
        cp_utf8(&mut bytes, "<T:Ljava/lang/Object;>Ldemo/Base<TT;>;"); // 13
        cp_utf8(&mut bytes, "RuntimeVisibleAnnotations"); // 14
        cp_utf8(&mut bytes, "Ldemo/Marker;"); // 15
        cp_utf8(&mut bytes, "secret"); // 16
        cp_utf8(&mut bytes, "I"); // 17
        cp_utf8(&mut bytes, "Ljava/util/List<Ljava/lang/String;>;"); // 18
        u16be(&mut bytes, 0x0021);
        u16be(&mut bytes, 2);
        u16be(&mut bytes, 4);
        u16be(&mut bytes, 0);
        u16be(&mut bytes, 2);
        u16be(&mut bytes, 0x0001);
        u16be(&mut bytes, 7);
        u16be(&mut bytes, 8);
        u16be(&mut bytes, 1);
        u16be(&mut bytes, 12);
        u32be(&mut bytes, 2);
        u16be(&mut bytes, 18);
        u16be(&mut bytes, 0x0002);
        u16be(&mut bytes, 16);
        u16be(&mut bytes, 17);
        u16be(&mut bytes, 0);
        u16be(&mut bytes, 2);
        for descriptor in [10, 11] {
            u16be(&mut bytes, 0x0001);
            u16be(&mut bytes, 9);
            u16be(&mut bytes, descriptor);
            u16be(&mut bytes, 0);
        }
        u16be(&mut bytes, 2);
        u16be(&mut bytes, 12);
        u32be(&mut bytes, 2);
        u16be(&mut bytes, 13);
        u16be(&mut bytes, 14);
        u32be(&mut bytes, 6);
        u16be(&mut bytes, 1);
        u16be(&mut bytes, 15);
        u16be(&mut bytes, 0);
        bytes
    }
    fn zip_fixture(name: &str, data: &[u8], method: u16) -> Vec<u8> {
        let compressed = if method == 8 {
            let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap()
        } else {
            data.to_vec()
        };
        let crc = crc32(data);
        let mut zip = Vec::new();
        let local_offset = zip.len() as u32;
        u32le_write(&mut zip, 0x04034b50);
        u16le_write(&mut zip, 20);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, method);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 0);
        u32le_write(&mut zip, crc);
        u32le_write(&mut zip, compressed.len() as u32);
        u32le_write(&mut zip, data.len() as u32);
        u16le_write(&mut zip, name.len() as u16);
        u16le_write(&mut zip, 0);
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(&compressed);
        let directory_offset = zip.len() as u32;
        u32le_write(&mut zip, 0x02014b50);
        u16le_write(&mut zip, 20);
        u16le_write(&mut zip, 20);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, method);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 0);
        u32le_write(&mut zip, crc);
        u32le_write(&mut zip, compressed.len() as u32);
        u32le_write(&mut zip, data.len() as u32);
        u16le_write(&mut zip, name.len() as u16);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 0);
        u32le_write(&mut zip, 0);
        u32le_write(&mut zip, local_offset);
        zip.extend_from_slice(name.as_bytes());
        let directory_size = zip.len() as u32 - directory_offset;
        u32le_write(&mut zip, 0x06054b50);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 0);
        u16le_write(&mut zip, 1);
        u16le_write(&mut zip, 1);
        u32le_write(&mut zip, directory_size);
        u32le_write(&mut zip, directory_offset);
        u16le_write(&mut zip, 0);
        zip
    }
    fn u16le_write(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn u32le_write(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn parses_class_members_inheritance_generics_and_annotations() {
        let (ty, annotations) = parse_class(&fixture_class()).unwrap();
        assert_eq!(ty.qualified_name, "demo.Widget");
        assert_eq!(ty.super_class.as_deref(), Some("demo.Base<T>"));
        assert_eq!(ty.type_parameters, vec!["T"]);
        assert_eq!(
            ty.members
                .iter()
                .filter(|member| member.name == "run")
                .count(),
            2
        );
        assert_eq!(
            ty.members
                .iter()
                .find(|member| member.name == "items")
                .unwrap()
                .type_name
                .as_deref(),
            Some("java.util.List<java.lang.String>")
        );
        assert_eq!(
            ty.members
                .iter()
                .find(|member| member.name == "secret")
                .unwrap()
                .visibility,
            MemberVisibility::Private
        );
        assert_eq!(
            annotations.get("demo.Widget").unwrap(),
            &vec!["demo.Marker".to_owned()]
        );
    }

    #[test]
    fn indexes_stored_and_deflated_jar_entries() {
        let class = fixture_class();
        for method in [0, 8] {
            let jar = zip_fixture("demo/Widget.class", &class, method);
            let entries = read_zip(&jar).unwrap();
            assert_eq!(entries.len(), 1);
            let (ty, _) = parse_class(&entries[0].1).unwrap();
            assert_eq!(ty.qualified_name, "demo.Widget");
        }
    }

    #[test]
    fn indexes_standalone_class_files_and_materializes_definition_stubs() {
        let root = std::env::temp_dir().join(format!(
            "jenkins-knowledge-classpath-test-{}",
            std::process::id()
        ));
        let class_path = root.join("classes/demo/Widget.class");
        fs::create_dir_all(class_path.parent().unwrap()).unwrap();
        fs::write(&class_path, fixture_class()).unwrap();

        let index = index_classpath(&[class_path], 21);
        let ty = index.find_type("demo.Widget");
        assert_eq!(ty.len(), 1);
        assert_eq!(
            ty[0]
                .members
                .iter()
                .filter(|member| member.name == "run")
                .count(),
            2
        );

        let stub_root = root.join("stubs");
        let (stub_path, line) = index
            .materialize_definition_stub(&stub_root, "demo.Widget", "run")
            .unwrap()
            .unwrap();
        let source = fs::read_to_string(&stub_path).unwrap();
        assert!(source.contains("public class Widget<T> extends demo.Base<T>"));
        assert!(source.contains("public void run(int arg0) {}"));
        assert!(line > 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn selects_multi_release_entries() {
        assert_eq!(
            versioned_entry("META-INF/versions/17/java/lang/String.class"),
            Some(("java/lang/String.class", 17))
        );
        assert_eq!(versioned_entry("META-INF/versions/8/A.class"), None);
    }

    #[test]
    fn rejects_truncated_zip() {
        assert!(read_zip(&[0; 32]).is_err());
    }
}
