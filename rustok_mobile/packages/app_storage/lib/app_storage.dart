/// Platform foundation storage capability for the Flutter clients.
///
/// The device-scoped durable key/value seam belongs to the platform
/// foundation, not to any single domain module: the Auth session store, the
/// Catalog cart reference and the checkout attempt journal all persist through
/// this same owner. Module packages depend on [SecureValueStore]; the host
/// application selects [FlutterSecureValueStore] at composition time.
library app_storage;

export 'src/secure_value_store.dart';
