# RusTok Next document security

This framework-neutral package owns nonce issuance/validation, ingress CSP
header stripping, non-document request classification and strict target
document policies for Next Admin and Next Storefront. The storefront
connects only to its same-origin gateway; the admin profile permits secure
HTTPS/WSS connections and forbids embedding the admin document. Development
can admit eval and local WebSockets only in the explicitly opted-in profile.
Neither profile permits inline script/style attributes or unsafe-inline.

The host owns route classification, authorization, request header forwarding
and delivery of the exact same policy as an enforced or report-only response.
The admin's report-only rollout is not enforcement; the isolated richtext
frame continues to own its own separate policy.
