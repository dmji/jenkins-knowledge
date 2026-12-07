package parity.traits
trait DeployTrait { void deployTraitMethod() {} }
class TraitFixture implements DeployTrait {}
def fixture = new TraitFixture()
fixture.deployT
