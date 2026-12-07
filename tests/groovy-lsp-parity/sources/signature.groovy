package parity.signature
trait SignatureTrait {
    String combine(String left, Integer right) { left }
}
class SignatureFixture implements SignatureTrait {}
def fixture = new SignatureFixture()
fixture.combine("x", 1)
