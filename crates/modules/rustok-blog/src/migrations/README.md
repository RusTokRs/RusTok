# Blog schema contribution

The installer and Blog runtime use the same schema in the `rustok-blog`
owner package. The installer selects `migrations` without default features;
`server` includes the same contribution. It preserves
Blog's migration identities and ordering without selecting its runtime or UI.
Uninstalling Blog does not roll back migrations or drop stored Blog data.
