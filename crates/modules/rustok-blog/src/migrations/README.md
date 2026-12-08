# Blog schema contribution

The installer and Blog runtime both use the same schema package. It preserves
Blog's migration identities and ordering without selecting its runtime or UI.
Uninstalling Blog does not roll back migrations or drop stored Blog data.
