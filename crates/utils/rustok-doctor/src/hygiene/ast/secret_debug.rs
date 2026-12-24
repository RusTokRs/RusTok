//! Review direct Debug exposure at documented configuration and credential-owner boundaries.
//! This is not a general sensitive-data detector or a proof of logging flow.
use std::path::Path;

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, FnArg, GenericArgument, ImplItem, Item, Member, Pat, Stmt, Token, Type};

use super::{AstFinding, Severity};
use crate::catalog::rule::DEBUG_CONFIG_SECRET_REDACTION;
use crate::syntax::conditional_attributes;

type Owners = &'static [(&'static str, &'static [&'static str])];

const SETTINGS: Owners = &[
    ("RegistryRemoteExecutorSettings", &["shared_token"]),
    ("CacheSettings", &["redis_url"]), // Historical owner; now CacheDeploymentSettings.
    ("EmailSettings", &["from", "reset_base_url"]),
    ("SmtpSettings", &["username", "password"]),
    ("SearchSettings", &["url", "api_key"]),
];
const HOST: Owners = &[
    ("HostConfig", &["settings"]),
    ("DatabaseConfig", &["uri"]),
    ("JwtConfig", &["mac_root"]),
];
const CACHE: Owners = &[("CacheDeploymentSettings", &["redis_url"])];
const IGGY: Owners = &[
    ("BundledConfig", &["arguments", "environment"]),
    (
        "ExternalConfig",
        &[
            "addresses",
            "username",
            "password",
            "tls_domain",
            "tls_ca_file",
        ],
    ),
];
const CONNECTOR: Owners = &[
    ("BundledConnectorConfig", &["arguments", "environment"]),
    (
        "ExternalConnectorConfig",
        &[
            "addresses",
            "username",
            "password",
            "tls_domain",
            "tls_ca_file",
        ],
    ),
    ("SubscriberMessageMetadata", &["ack_token"]),
];
const STORAGE: Owners = &[
    ("LocalStorageConfig", &["base_url"]),
    (
        "S3StorageConfig",
        &[
            "endpoint_url",
            "access_key_id",
            "secret_access_key",
            "session_token",
            "public_base_url",
        ],
    ),
];
const AUTH_GRAPHQL: Owners = &[
    ("SignInInput", &["email", "password"]),
    ("SignUpInput", &["email", "password", "name"]),
    ("RefreshTokenInput", &["refresh_token"]),
    ("ForgotPasswordInput", &["email"]),
    ("ResetPasswordInput", &["token", "new_password"]),
    ("AuthPayload", &["access_token", "refresh_token"]),
    (
        "RequestEmailChangeInput",
        &["new_email", "current_password"],
    ),
    ("ConfirmEmailChangeInput", &["token"]),
    ("ChangePasswordInput", &["current_password", "new_password"]),
    ("AcceptInviteInput", &["token", "password", "name"]),
];
const SIEM_WEBHOOK: Owners = &[(
    "SiemWebhookConfig",
    &["url", "auth_header", "extra_headers"],
)];
const SECURITY_POLICY: Owners = &[("SecurityPolicy", &["captcha_secret_key"])];
const SECURITY_POLICY_INPUT: Owners = &[("UpdateSecurityPolicyInput", &["captcha_secret_key"])];
const SECURITY_POLICY_MODEL: Owners = &[("Model", &["captcha_secret_key"])];
const INSTALLER_SEED: Owners = &[
    ("SeedUserRequest", &["password"]),
    ("SeedExecutionRequest", &["demo_customer_password"]),
];
const AUTH_ADMIN_CORE: Owners = &[
    ("LoginRequest", &["email", "password"]),
    ("RegisterRequest", &["email", "password", "name"]),
    ("PasswordResetRequest", &["email"]),
    ("PasswordConfirmationInput", &["token", "password"]),
    ("EmailChangeRequest", &["current_password"]),
    (
        "ChangePasswordRequest",
        &["token", "current_password", "new_password"],
    ),
];
const AUTH_ADMIN_MODEL: Owners = &[
    ("CreateUserInput", &["password"]),
    ("IssuedUserInvite", &["token"]),
];
const AUTH_ADMIN_TRANSPORT: Owners = &[("ApiRequestContext", &["token"])];
const AUTH_COOKIE_RESPONSE: Owners = &[("CookieSessionResponse", &["access_token"])];
const AUTH_UI_SESSION: Owners = &[("AuthSession", &["token"])];

const AUTH_BOOTSTRAP: Owners = &[("AuthUserBootstrapRequest", &["email", "name", "password"])];
const AUTH_REST: Owners = &[
    ("AuthResponse", &["access_token", "refresh_token"]),
    ("CookieSessionResponse", &["access_token"]),
    (
        "TokenRequest",
        &[
            "client_secret",
            "code",
            "redirect_uri",
            "code_verifier",
            "refresh_token",
        ],
    ),
    (
        "AuthorizeRequest",
        &["redirect_uri", "state", "code_challenge"],
    ),
    (
        "BrowserAuthorizeRequest",
        &["redirect_uri", "state", "code_challenge"],
    ),
    (
        "ConsentRequest",
        &["redirect_uri", "state", "code_challenge", "consent_csrf"],
    ),
    ("TokenResponse", &["access_token", "refresh_token"]),
    ("RevokeRequest", &["token", "client_secret"]),
];

fn path_names(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name)
}

fn plain_path(path: &syn::Path, names: &[&str]) -> bool {
    path_names(path, names) && path.segments.iter().all(|part| part.arguments.is_empty())
}

fn debug_path(path: &syn::Path) -> bool {
    plain_path(path, &["Debug"])
        || plain_path(path, &["std", "fmt", "Debug"])
        || plain_path(path, &["core", "fmt", "Debug"])
        || plain_path(path, &["fmt", "Debug"])
}

fn string_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(p) if p.qself.is_none()
        && (plain_path(&p.path, &["String"]) || plain_path(&p.path, &["std", "string", "String"])
            || plain_path(&p.path, &["alloc", "string", "String"])))
}

fn raw_type(ty: &Type, siem_headers: bool) -> bool {
    if string_type(ty) {
        return true;
    }
    let Type::Path(p) = ty else {
        return false;
    };
    if p.qself.is_some() {
        return false;
    }
    if plain_path(&p.path, &["serde_json", "Value"]) {
        return true;
    }
    let one_string = path_names(&p.path, &["Option"])
        || path_names(&p.path, &["std", "option", "Option"])
        || path_names(&p.path, &["core", "option", "Option"])
        || path_names(&p.path, &["Vec"])
        || path_names(&p.path, &["std", "vec", "Vec"])
        || path_names(&p.path, &["alloc", "vec", "Vec"]);
    let string_map = path_names(&p.path, &["BTreeMap"])
        || path_names(&p.path, &["std", "collections", "BTreeMap"])
        || path_names(&p.path, &["alloc", "collections", "BTreeMap"])
        || (siem_headers
            && (path_names(&p.path, &["HashMap"])
                || path_names(&p.path, &["std", "collections", "HashMap"])));
    if p.path
        .segments
        .iter()
        .rev()
        .skip(1)
        .any(|part| !part.arguments.is_empty())
    {
        return false;
    }
    matches!(
        p.path.segments.last().map(|part| &part.arguments),
        Some(syn::PathArguments::AngleBracketed(args))
            if ((one_string && args.args.len() == 1) || (string_map && args.args.len() == 2))
                && args.args.iter().all(|arg| matches!(arg, GenericArgument::Type(ty) if string_type(ty)))
    )
}

fn derives_debug(attr: &syn::Attribute) -> bool {
    attr.path().is_ident("derive")
        && attr
            .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
            .is_ok_and(|paths| paths.iter().any(debug_path))
}

fn expr_ident(expr: &Expr, name: &syn::Ident) -> bool {
    matches!(expr, Expr::Path(p) if p.qself.is_none() && p.path.is_ident(name))
}

fn direct_value(mut expr: &Expr) -> &Expr {
    // Bounded peeling of references and parentheses. Other transformations,
    // including formatting, helper calls and aliases, are not inferred.
    for _ in 0..16 {
        expr = match expr {
            Expr::Reference(r) => &r.expr,
            Expr::Paren(p) => &p.expr,
            Expr::Group(g) => &g.expr,
            _ => break,
        };
    }
    expr
}

fn raw_self_field(expr: &Expr, fields: &[&syn::Ident]) -> bool {
    matches!(direct_value(expr), Expr::Field(field)
        if matches!(&field.member, Member::Named(name) if fields.contains(&name))
            && matches!(field.base.as_ref(), Expr::Path(p) if p.qself.is_none() && p.path.is_ident("self")))
}

fn finding(line: usize, derived: bool) -> AstFinding {
    AstFinding {
        line,
        pattern_id: DEBUG_CONFIG_SECRET_REDACTION,
        rule_name: if derived {
            "Derived Debug On Secret-Bearing Owner Type"
        } else {
            "Raw Secret-Bearing Field In Debug Formatter"
        },
        severity: Severity::High,
        message: if derived {
            "A documented secret-bearing owner type derives Debug while retaining a recognized raw credential, configuration or opaque acknowledgement field."
        } else {
            "A recognized raw credential, configuration or opaque acknowledgement field is passed directly to the owner's Debug formatter."
        }
        .to_owned(),
        suggested_fix: "Use an explicit Debug field allowlist and configured-state facts or omission for sensitive fields. Verify compact and pretty formatting with independent synthetic sentinels."
            .to_owned(),
    }
}

fn formatter_bodies<'a>(
    implementation: &'a syn::ItemImpl,
    owner: &syn::Ident,
) -> impl Iterator<Item = (&'a syn::Ident, &'a Expr)> {
    let admitted = !conditional_attributes(&implementation.attrs)
        && implementation
            .trait_
            .as_ref()
            .is_some_and(|(path, _)| debug_path(path))
        && matches!(implementation.self_ty.as_ref(), Type::Path(p) if p.qself.is_none() && p.path.is_ident(owner));
    implementation.items.iter().filter_map(move |item| {
        let ImplItem::Fn(method) = item else {
            return None;
        };
        if !admitted
            || method.sig.ident != "fmt"
            || conditional_attributes(&method.attrs)
            || method.sig.inputs.len() != 2
            || !matches!(method.sig.inputs.first(), Some(FnArg::Receiver(_)))
            || method.block.stmts.len() != 1
        {
            return None;
        }
        let Some(FnArg::Typed(arg)) = method.sig.inputs.iter().nth(1) else {
            return None;
        };
        let Pat::Ident(formatter) = arg.pat.as_ref() else {
            return None;
        };
        let Some(Stmt::Expr(expr, None)) = method.block.stmts.last() else {
            return None;
        };
        Some((&formatter.ident, expr))
    })
}

fn formatter_lines(formatter: &syn::Ident, expr: &Expr, raw: impl Fn(&Expr) -> bool) -> Vec<usize> {
    let Expr::MethodCall(finish) = expr else {
        return Vec::new();
    };
    if conditional_attributes(&finish.attrs) || finish.method != "finish" || !finish.args.is_empty()
    {
        return Vec::new();
    }
    let mut current = finish.receiver.as_ref();
    let mut lines = Vec::new();
    // Admit only the direct formatter.debug_struct(...).field(...).finish()
    // chain. Unknown builder aliases, write! and other flows stay owner review.
    for _ in 0..64 {
        let Expr::MethodCall(call) = current else {
            break;
        };
        if conditional_attributes(&call.attrs) {
            break;
        }
        if call.method == "debug_struct"
            && call.args.len() == 1
            && expr_ident(&call.receiver, formatter)
        {
            lines.reverse();
            return lines;
        }
        if call.method != "field" || call.args.len() != 2 {
            break;
        }
        if call.args.iter().nth(1).is_some_and(&raw) {
            lines.push(call.method.span().start().line);
        }
        current = &call.receiver;
    }
    Vec::new()
}

fn scan_formatter(
    implementation: &syn::ItemImpl,
    owner: &syn::Ident,
    fields: &[&syn::Ident],
    findings: &mut Vec<AstFinding>,
) {
    for (formatter, expr) in formatter_bodies(implementation, owner) {
        findings.extend(
            formatter_lines(formatter, expr, |arg| raw_self_field(arg, fields))
                .into_iter()
                .map(|line| finding(line, false)),
        );
    }
}

// The acknowledgement token's historical consumer_id and current
// delivery_nonce are opaque connector state. Other enum fields and other
// variants are not sensitive merely because of their type.
fn opaque_ack_field(field: &syn::Field) -> bool {
    if conditional_attributes(&field.attrs) {
        return false;
    }
    let Some(name) = &field.ident else {
        return false;
    };
    (name == "consumer_id" && string_type(&field.ty))
        || (name == "delivery_nonce"
            && matches!(&field.ty, Type::Path(p) if p.qself.is_none()
            && (plain_path(&p.path, &["Uuid"]) || plain_path(&p.path, &["uuid", "Uuid"]))))
}

fn scan_secret_enum(
    file: &syn::File,
    owner_name: &str,
    variant_name: &str,
    raw_field: impl Fn(&syn::Field) -> bool,
    findings: &mut Vec<AstFinding>,
) {
    for item in &file.items {
        let Item::Enum(owner) = item else {
            continue;
        };
        if owner.ident != owner_name || conditional_attributes(&owner.attrs) {
            continue;
        }
        let Some(variant) = owner.variants.iter().find(|variant| {
            variant.ident == variant_name && !conditional_attributes(&variant.attrs)
        }) else {
            continue;
        };
        let fields: Vec<_> = variant
            .fields
            .iter()
            .filter(|field| !conditional_attributes(&field.attrs) && raw_field(field))
            .filter_map(|field| field.ident.as_ref())
            .collect();
        if fields.is_empty() {
            continue;
        }
        if let Some(attr) = owner.attrs.iter().find(|attr| derives_debug(attr)) {
            findings.push(finding(attr.span().start().line, true));
        }
        for item in &file.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            for (formatter, expr) in formatter_bodies(implementation, &owner.ident) {
                let Expr::Match(matched) = expr else {
                    continue;
                };
                if !matches!(matched.expr.as_ref(), Expr::Path(p) if p.qself.is_none() && p.path.is_ident("self"))
                {
                    continue;
                }
                for arm in &matched.arms {
                    let Pat::Struct(pattern) = &arm.pat else {
                        continue;
                    };
                    if conditional_attributes(&arm.attrs)
                        || conditional_attributes(&pattern.attrs)
                        || pattern.qself.is_some()
                        || !(plain_path(&pattern.path, &["Self", variant_name])
                            || plain_path(&pattern.path, &[owner_name, variant_name]))
                    {
                        continue;
                    }
                    let bindings: Vec<_> = pattern
                        .fields
                        .iter()
                        .filter_map(|field| {
                            let Member::Named(name) = &field.member else {
                                return None;
                            };
                            let Pat::Ident(binding) = field.pat.as_ref() else {
                                return None;
                            };
                            (!conditional_attributes(&field.attrs)
                                && fields.contains(&name)
                                && binding.subpat.is_none())
                            .then_some(&binding.ident)
                        })
                        .collect();
                    findings.extend(
                        formatter_lines(formatter, &arm.body, |arg| {
                            bindings
                                .iter()
                                .any(|binding| expr_ident(direct_value(arg), binding))
                        })
                        .into_iter()
                        .map(|line| finding(line, false)),
                    );
                }
            }
        }
    }
}

pub(in crate::hygiene) fn scan(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    let owners = if path.ends_with("apps/server/src/common/settings.rs") {
        SETTINGS
    } else if path.ends_with("apps/server/src/host.rs") {
        HOST
    } else if path.ends_with("crates/modules/rustok-cache/src/settings.rs") {
        CACHE
    } else if path.ends_with("crates/modules/rustok-iggy/src/config.rs") {
        IGGY
    } else if path.ends_with("crates/modules/rustok-iggy-connector/src/lib.rs") {
        CONNECTOR
    } else if path.ends_with("crates/utils/rustok-storage/src/runtime.rs") {
        STORAGE
    } else if path.ends_with("crates/modules/rustok-auth/src/graphql/auth_types.rs") {
        AUTH_GRAPHQL
    } else if path.ends_with("crates/modules/rustok-auth/src/bootstrap.rs") {
        AUTH_BOOTSTRAP
    } else if path.ends_with("crates/modules/rustok-auth/admin/src/core.rs") {
        AUTH_ADMIN_CORE
    } else if path.ends_with("crates/modules/rustok-auth/admin/src/model.rs") {
        AUTH_ADMIN_MODEL
    } else if path.ends_with("crates/modules/rustok-auth/admin/src/transport/mod.rs") {
        AUTH_ADMIN_TRANSPORT
    } else if path.ends_with("crates/modules/rustok-auth/ui/src/transport/cookie_adapter.rs") {
        AUTH_COOKIE_RESPONSE
    } else if path.ends_with("crates/ui/rustok-ui-auth/src/lib.rs") {
        AUTH_UI_SESSION
    } else if path.ends_with("crates/modules/rustok-auth/src/rest.rs") {
        AUTH_REST
    } else if path.ends_with("crates/libs/rustok-core/src/security/audit.rs") {
        SIEM_WEBHOOK
    } else if path.ends_with("crates/modules/rustok-security/src/domain/mod.rs") {
        SECURITY_POLICY
    } else if path.ends_with("crates/modules/rustok-security/src/dto/mod.rs") {
        SECURITY_POLICY_INPUT
    } else if path.ends_with("crates/modules/rustok-security/src/entities/policy.rs") {
        SECURITY_POLICY_MODEL
    } else if path.ends_with("crates/utils/rustok-installer/src/seed.rs") {
        INSTALLER_SEED
    } else if path.ends_with("crates/utils/rustok-installer/src/secrets.rs") {
        &[]
    } else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    if path.ends_with("crates/modules/rustok-iggy-connector/src/lib.rs") {
        scan_secret_enum(
            file,
            "ConnectorAckToken",
            "IggySdk",
            opaque_ack_field,
            &mut findings,
        );
    } else if path.ends_with("crates/utils/rustok-installer/src/secrets.rs") {
        // A SecretRef is an operator-owned locator; the Plaintext value
        // carries the actual database URL or administrator password.
        scan_secret_enum(
            file,
            "SecretValue",
            "Plaintext",
            |field| {
                field.ident.as_ref().is_some_and(|name| name == "value") && string_type(&field.ty)
            },
            &mut findings,
        );
    }
    // Only top-level, unconditional owner declarations and recognized raw
    // types. A redacting wrapper or unrelated same-named type is not selected.
    for item in &file.items {
        let Item::Struct(item) = item else {
            continue;
        };
        if conditional_attributes(&item.attrs) {
            continue;
        }
        let Some((_, names)) = owners.iter().find(|(name, _)| item.ident == *name) else {
            continue;
        };
        let fields: Vec<_> = item
            .fields
            .iter()
            .filter_map(|field| {
                let name = field.ident.as_ref()?;
                (!conditional_attributes(&field.attrs)
                    && names.iter().any(|expected| name == *expected)
                    && raw_type(
                        &field.ty,
                        item.ident == "SiemWebhookConfig" && name == "extra_headers",
                    ))
                .then_some(name)
            })
            .collect();
        if fields.is_empty() {
            continue;
        }
        if let Some(attr) = item.attrs.iter().find(|attr| derives_debug(attr)) {
            findings.push(finding(attr.span().start().line, true));
        }
        for item_impl in &file.items {
            if let Item::Impl(implementation) = item_impl {
                scan_formatter(implementation, &item.ident, &fields, &mut findings);
            }
        }
    }
    findings
}
