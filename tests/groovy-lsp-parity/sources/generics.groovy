package parity.generics
class Item { void toUpperCase() {} }
class Box<T> { T value }
class GenericFixture {
    void run() {
        Box<Item> box = new Box<Item>()
        box.value.toU
    }
}
