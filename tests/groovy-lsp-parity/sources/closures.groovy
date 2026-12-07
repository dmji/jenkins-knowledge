package parity.closures
class DelegateFixture { void delegateMethod() {} }
class ClosureFixture {
    void run() {
        def action = {
            delegate = new DelegateFixture()
            resolveStrategy = Closure.DELEGATE_FIRST
            delegateM
        }
    }
}
