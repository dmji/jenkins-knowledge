package parity.inheritance
class BaseFixture { void inheritedMethod() {} }
class ChildFixture extends BaseFixture {}
def child = new ChildFixture()
child.inheritedM
