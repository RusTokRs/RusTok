# rustok-test-host

Development dependency for integration fixtures that require a real embedded
platform owner. Commerce and SEO use the same module registration, schema
builders and readers as the platform. Fixture functions create isolated
test data and return application contracts. They expose no Tenant services
or entities. Keep runtime code and the owner-independent
[rustok-test-utils](../rustok-test-utils/README.md) independent of this crate.
