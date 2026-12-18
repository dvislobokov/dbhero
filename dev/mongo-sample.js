// Only run during first initialization of the disposable lab.
const shop = db.getSiblingDB("shop");
shop.createCollection("orders", {
    validator: {
        $jsonSchema: {
            bsonType: "object",
            required: ["status", "items"],
            properties: {
                status: {enum: ["new", "paid", "shipped"]},
                items: {bsonType: "array"}
            }
        }
    }
});
shop.orders.insertMany([
    {status: "new", items: [{sku: "mug", qty: 2}], placed: ISODate("2026-03-01T10:15:00Z")},
    {status: "paid", items: [{sku: "book", qty: 1}, {sku: "mug", qty: 1}],
        placed: ISODate("2026-03-02T08:30:00Z"), payment: {amount: NumberDecimal("31.95"), currency: "EUR"}},
    {status: "shipped", items: [{sku: "pen", qty: 4}], placed: ISODate("2026-03-03T11:00:00Z"),
        delivery: {city: "Helsinki", tracking: "FI1234"}}
]);
shop.orders.createIndex({status: 1, placed: -1}, {name: "status_by_date"});
shop.createView("paid_orders", "orders", [{$match: {status: "paid"}}]);
