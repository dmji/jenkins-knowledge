---
title: CI validation model
---

# CI validation model

CI is split by the cost and scope of the contract being checked. Fast PR validation must retain Linux x86_64 and Windows x86_64 coverage without building unsupported release targets or repeating the same workspace build in several jobs.

## Baseline measurement

The pre-optimization workflows were measured on PR [#167](https://github.com/dmji/jenkins-knowledge/pull/167) on 2026-12-02:

| Workflow | Run | Jobs | Wall-clock | Result |
| --- | --- | ---: | ---: | --- |
| Rust CI | [#517](https://github.com/dmji/jenkins-knowledge/actions/runs/46841031428) | 5 | 3m 14s | success |
| Jenkins 2.356 integration | [#111](https://github.com/dmji/jenkins-knowledge/actions/runs/46841031287) | 2 | 3m 33s | success |
| Prebuilt Knowledge Package | [#94](https://github.com/dmji/jenkins-knowledge/actions/runs/46841031114) | 6 | 7m 41s | success |

The three workflows ran concurrently: **13 jobs and 7m 41s wall-clock**. Documentation Pages and Neovim integration added two small jobs outside that total. The duplicate work was visible in the job graph:

- Rust CI ran workspace validation, cross-component tests, extension-host acceptance, and two scanner portability jobs (macOS and Windows).
- Jenkins integration ran both the live Jenkins collection and the Compose demo for the same PR.
- Prebuilt validation ran the deep reference package, a separate VSIX build, and four tool-bundle builds (Linux, Windows, macOS Intel, and macOS ARM).

## PR validation after consolidation

| Workflow | Jobs | Responsibility |
| --- | ---: | --- |
| Rust CI | 3 | Linux workspace/contracts/container validation; parallel VS Code extension-host and single VSIX packaging; native Windows x64 scanner test |
| Jenkins 2.356 integration | 1 | Live Jenkins collection and VS Code acceptance, only for collection/LSP integration changes |
| Prebuilt Knowledge Package | 3 | Deep package validation plus native Linux x86_64 and Windows x86_64 tool bundles, only for release-contract changes |

The cross-component contract test now runs inside the main Linux validation job rather than creating a separate workspace build. VS Code unit tests run in that same validation job; the extension-host test remains parallel because it needs its own VS Code runtime and fixture packages. This keeps the expensive extension-host acceptance path without adding another full workspace test job.

Editor-only changes no longer start the deep reference-package build or the live Jenkins integration. The platform-independent VSIX is packaged once in Rust CI for PR validation and once in the tagged release workflow; it is never built per operating system.

The live Jenkins workflow no longer starts the Compose demo on pull requests. The standalone [Jenkins Compose demo workflow](https://github.com/dmji/jenkins-knowledge/blob/master/.github/workflows/jenkins-demo.yml) runs for changes to the demo harness, on a weekly schedule, or by manual dispatch. The release workflow also runs the full Jenkins 2.356 integration matrix and Compose demo as gates. Version-tag publication waits for the deep prebuilt package, Linux/Windows x64 tool bundles, platform-independent VSIX, full live Jenkins collection plus VS Code acceptance, and the Compose demo to succeed.

### Measurement from the optimization PR

PR [#168](https://github.com/dmji/jenkins-knowledge/pull/168) changed the workflows themselves, so path filters intentionally selected the broad validation scope. The three core workflows completed successfully:

| Workflow | Run | Jobs returned (success / skipped) | Wall-clock | Result |
| --- | --- | ---: | ---: | --- |
| Rust CI | [#46855000478](https://github.com/dmji/jenkins-knowledge/actions/runs/46855000478) | 3 (3 / 0) | 3m 11s | success |
| Jenkins 2.356 integration | [#46855000456](https://github.com/dmji/jenkins-knowledge/actions/runs/46855000456) | 1 (1 / 0) | 3m 04s | success |
| Prebuilt Knowledge Package | [#46855000290](https://github.com/dmji/jenkins-knowledge/actions/runs/46855000290) | 7 (3 / 4) | 7m 22s | success |

The core workflows returned 11 jobs, of which 7 ran and 4 release-only jobs were skipped for a pull request. Their combined wall-clock was **7m 22s**, versus 13 executed jobs and 7m 41s before the change. This is a broad-scope workflow-change run, not a like-for-like editor-only PR; the intended path-filter savings for ordinary editor-only changes are therefore not quantified by this run. The PR also passed the separate Compose demo (2m 48s), Documentation Pages (25s), and Neovim integration (8s).

## Supported release platforms

Only Linux x86_64 and Windows x86_64 are built and published. Linux validation runs natively in the main Rust CI job; Windows scanner tests and packaged tool bundles run on native Windows runners. macOS, ARM, and other targets are intentionally absent from both CI and release matrices, matching [Issue #143](https://github.com/dmji/jenkins-knowledge/issues/143).

## Measuring subsequent changes

For each CI optimization, compare the workflow run's `created_at` and `updated_at` timestamps for wall-clock time, count the jobs returned for that run, and record the head SHA. Compare equivalent PR scopes: editor-only changes should not be compared with release-contract changes, which intentionally run the deep package and native bundle checks. Do not claim a time improvement from job-count reduction alone.
