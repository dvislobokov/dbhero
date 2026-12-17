db.getSiblingDB("admin").createUser({
    user: "dbhero",
    pwd: process.env.DBHERO_PASSWORD,
    roles: [{role: "readWrite", db: "shop"}]
});
