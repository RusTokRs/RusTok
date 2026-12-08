# Forms schema contribution

The platform installer selects the `migrations` feature of `rustok-forms`
without default features. The Forms runtime's `server` feature includes the
same schema contribution.
Removing Forms from a native build does not roll back its storage migration
or delete previously submitted data.
