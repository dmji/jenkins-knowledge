package parity.generics
class GenericFixture {
    void run() {
        List<String> values = ["a"]
        values.each { item -> item.toU }
    }
}
