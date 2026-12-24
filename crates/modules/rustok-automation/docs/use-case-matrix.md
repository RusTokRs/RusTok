# Automation use-case matrix

This product discovery document maps outcomes to candidate Automation capabilities.
Its scope is all native module manifests in the repository at main
`9ac58653081b5a36575911d6bdccfc31f995bf39`, grouped by business area, plus
explicit future use cases. The rows describe target behavior. Module presence
does not establish that a usable action, event, or admin surface exists.
See the [owner registry](../../../../docs/modules/registry.md), the
[Automation implementation plan](implementation-plan.md), and the
[Workflow and Automation decision](../../../../DECISIONS/2026-12-22-workflow-and-automation.md).

## Product goals

- Let an authorized business administrator configure a process within a tenant
  and change routine rules without a release. Measure lead time from a policy
  change to publication and the share of changes requiring developer work.
- Let the person doing the work see what is waiting, who can act, and what
  happens next in the relevant business workspace. Measure time waiting for
  decisions, overdue work, and manual transfers between systems.
- Let an operator explain an outcome and recover safely. Measure failed and
  ambiguous effects, time to resolution, and duplicate business effects.
- Let module and integration developers contribute reusable triggers, queries,
  and actions through published contracts. Prove reuse by running equivalent
  process behavior against two domains and by adding a contributor through the
  supported extension point.

## Scenario families

**Reaction** starts from an event or schedule and performs work. **Case**
tracks progress for a specific subject over time and accepts named transitions.
**Policy** makes a decision that an owning business operation must enforce.
**Operations** surfaces exceptions and routes authorized remediation. One
business process may combine families. Policy cases require an explicit owner
admission contract, including behavior when automation is absent or fails.

## Domain matrix

| Area and owner modules | Outcome and representative scenario | Family | Authority and evidence required |
| --- | --- | --- | --- |
| Site and editorial content — `content`, `blog`, `pages`, `page_builder` | Route a submitted revision by site, content type, and language. Request changes, approve, wait for the release window, then publish the approved revision. | Case, policy | The content owner validates revision, publish permissions, and any mandatory approval. Editing the approved revision requires a new decision where configured. |
| Localization — `translation` | Start review for required locales, request corrections, track readiness for a release, and escalate overdue reviews. | Case, policy | Translation owns revision applicability, required locales, glossary policy, QA, and apply receipts. Verify stale source changes and partial locale completion. |
| Editorial assets and discovery — `media`, `taxonomy`, `seo`, `navigation` | Review rights or metadata, propose classification, flag SEO issues, coordinate navigation changes after release. | Reaction, case | Owners enforce asset retention, term bindings, metadata authority, and visibility. A successful review cannot establish that an asset or page is publicly usable. |
| Community safety — `moderation`, `forum`, `comments` | Route a report by category, assign a moderator, escalate an overdue case, apply a decision, handle an appeal. | Case, operations | Moderation owns case decisions. Resource owners enforce visibility and actions against the exact item and revision. |
| Community participation — `groups`, `profiles`, `social_graph`, `reactions` | Review a membership request, welcome a new member, route a profile verification request, use aggregated engagement for a follow-up. | Case, reaction | Owners retain membership, privacy, and audience rules. Use authorized signals with bounded volume. |
| Intake — `forms` | Classify a submission, route it to the right queue, acknowledge receipt, and open a lead or request a correction. | Reaction, case | Forms owns acceptance, abuse controls, and submission data. External retries must preserve one lead per intended submission. |
| CRM — `deal`, `party`, `customer` | Lead intake, qualification, sales pipeline, quote review, follow-up reminders, handoff to billing or an external CRM. | Case, reaction, policy | Deal owns stage, revision, and transition rules. Party owns counterparty identity and business terms. Customer owns the retail profile. Verify repeated intake, merge and stage conflicts, and manual/API parity. |
| Customer support and service requests — future case owner, with `forms`, `tasks`, `messenger` as possible participants | Triage a request, assign an agent, pause SLA while awaiting the customer, reopen on reply, escalate or close. | Case, reaction | A support capability must own cases, customer visibility, and SLA policy. Confirm the case owner before binding customer data or transitions. |
| Campaigns and communications — `newsletter`, `notifications`, `email` | Welcome series, scheduled campaigns, reminders, channel fallback, and delivery failure handling. | Reaction, case | Respect subscription and notification preferences, audience and send limits. Verify unsubscribe while a send is waiting and ambiguous delivery. |
| Product catalog — `product`, `brand`, `product_relations`, `product_bundles` | Supplier import review, enrichment, publication approval, and follow-up for incomplete or rejected catalog records. | Case, policy | Product and related owners validate SKU, schema and publish rules. Verify import batches, stale revisions, and partial outcomes. |
| Checkout and purchase follow-up — `cart`, `commerce`, `pricing`, `region`, `tax` | Shopping-cart reminder or B2B approval before a supported order action. | Reaction, policy | Owners retain checkout consistency, pricing, currency and tax. Recheck current cart and quote at admission and stop reminders after conversion or consent withdrawal. |
| Orders and returns — `order`, `payment`, `fulfillment` | Review exceptional orders, handle partial fulfillment, open return or exchange cases, and follow payment or refund results. | Case, policy, operations | Owners authorize money, order, and shipping commands and report confirmed results. Verify concurrent cancellation, partial returns, and late or duplicate provider results. |
| Inventory and procurement — `inventory`, `billing`, future procurement capability | Start replenishment from shortage, seek purchasing approval, monitor arrivals and route discrepancies. | Reaction, case, policy | Inventory owns reservations and stock movements. Procurement needs an explicit owner for purchasing records and acceptance. Verify partial arrivals and duplicate notices. |
| Finance and accounting — `billing`, `finance`, `accounting` | Approve commercial documents, remind on overdue invoices, route unmatched payments and posting exceptions to staff. | Case, reaction, operations | Financial owners retain settlement, posting, balances and corrections in owner transactions. Verify segregation of duties, immutable receipts, and ambiguous settlement. |
| Marketplace onboarding and listings — `marketplace`, `marketplace_seller`, `marketplace_listing` | Collect seller documents, request corrections, issue a decision, and send listings through a separate review pipeline. | Case, policy | Seller and Listing own activation and publication. Verify seller isolation, review revision, and withdrawal while waiting. |
| Marketplace operations — `marketplace_allocation`, `marketplace_commission`, `marketplace_balance`, `marketplace_payout` | Route split-order or reconciliation exceptions and coordinate action on payout holds. | Operations, case | Owners calculate allocations and commissions, hold balances, and authorize payouts. A case decision alone has no financial effect. |
| Digital delivery — `digital_key`, `digiseller_connector` | Triage rejected supplier batches, handle delayed delivery and reconcile external sales. | Operations, case, reaction | Use opaque business references and owner receipts. Key custody, supplier admission, and key issuance remain with the owners. |
| Team work — `tasks`, `docs`, `messenger`, `calendar`, `calls` | Review a document, create assignments, offer meeting slots, follow up after a meeting or missed appointment. | Case, reaction | Owners retain task and document permissions, message audience, booking conflicts, and call access. Verify reassignment and cancellation. |
| Tenant-defined records — `flex` and the owner of the affected record type | Configure document routing, internal requests, or application-specific fields for conditions and forms. | Case, policy | Flex supplies admitted metadata and fields. Decide the canonical owner of any custom case or record before storing its lifecycle. |
| HR and internal access requests — future HR capability, `tasks`, `calendar`, `auth`, `rbac` | Onboard or offboard staff, collect approvals, schedule tasks and request access changes. | Case, policy | A personnel owner controls confidential records. Auth and RBAC enforce identity and access changes. Automation can request only explicitly delegated operations. |
| AI and custom steps — `ai`, `alloy` | Suggest classification, extract fields, draft material, or transform a payload, with review where policy requires it. | Reaction, case | Use admitted models, bounded inputs and explicit review/fallback. The script or model result cannot grant authority or replace the business decision. |
| Tenant and platform operations — `tenant`, `modules`, `channel`, `security` | Triage operational alerts, request rollout approval, and notify on unavailable integrations. | Operations, reaction | Platform owners retain deployment, security, settings, and tenant authority. Requests use explicit operator paths with current permissions. |
| Search and projection operations — `search`, `index`, `cache` | Report stale projections, route maintenance requests and notify when a rebuild is verified. | Operations | Read models and caches are evidence for operators. Owners control maintenance and authoritative eligibility. |
| Event infrastructure — `events`, `outbox`, `iggy_connector` | Deliver authorized triggers and surface stuck or failed delivery to operators. | Reaction, operations | Use the selected Events profile. Handle duplicates, delay, and replay through the delivery and business-owner contracts. |
| Integration and process tools — `automation`, `workflow` | Webhook-to-API and scheduled imports or exports to CRM, ERP, help desk, or analytics. Correlate responses, wait for completion, and handle failures. | All families | Automation owns authoring. Workflow owns durable execution and its journal. External effects use delegated credentials, scoped payloads, and a verified outcome or reconciliation. |

## Marketplace and multi-vendor capabilities

This comparison uses Virto's public product documentation, configurator, demos,
and release notes. Virto demonstrates visual editing for seller registration,
product submission, and order processing. Its release notes describe updating
the customer order status from seller order changes. Other documented features
in the table are marketplace capabilities. Each proposed Automation use in
RusToK needs an explicit owner contract and runtime evidence.
[Virto State Machine demo](https://virtocommerce.com/features/data-visualization-workflow) ·
[June release notes](https://www.virtocommerce.org/t/virto-s-release-notes-june-2025/796) ·
[July release notes](https://www.virtocommerce.org/t/virto-s-release-notes-july-2025/798/1)

RusToK already has Marketplace owners for sellers, listings, allocation,
commission, balance, and payouts. Marketplace owns family composition and
root surfaces. Start from these owners and their published operations when
checking feasibility. Seller, a product or SKU, a seller offer, a customer
order, an allocation, and a payout are separate business subjects. Verify the
production readiness of each required surface, event, and command separately.
[Marketplace plan](../../rustok-marketplace/docs/implementation-plan.md) ·
[Seller owner](../../rustok-marketplace-seller/docs/README.md) ·
[Listing owner](../../rustok-marketplace-listing/docs/README.md)

| Capability | Documented Virto reference | RusToK scenario and acceptance question |
| --- | --- | --- |
| Seller recruitment and onboarding | Operator invitations, self-registration, document collection, and application review. [Vendor onboarding](https://virtocommerce.com/features/vendor-onboarding) | Route by seller category or market, request corrections, time out incomplete applications, and track activation separately from the first listing. Seller owns membership, store bindings and eligibility. Test repeated invitation, rejected documents, and withdrawal while waiting. |
| Operator and vendor workspaces | Operators govern sellers and content. Vendors manage their own catalog, order handling and performance. [Marketplace capabilities](https://virtocommerce.com/marketplace/) | Let an operator configure the marketplace process and a vendor view and act on authorized steps from the relevant record. Check seller, store and role scope on every read, task, event, and command. A vendor must be unable to see another vendor's order lines or process context. |
| Switching seller context and handling seller withdrawal | An authorized user can switch between vendors in the Vendor Portal. [Vendor context release notes](https://www.virtocommerce.org/t/virto-s-release-notes-march-2025/767/1) | Bind a task and its run to the exact seller even when an operator or vendor member switches context. Model suspension and offboarding as RusToK scenarios. Decide how to stop new offers and allocations while authorized staff account for open orders, returns, or settlement obligations. |
| Seller catalog import and synchronization | Vendors can import a catalog, maintain product data and stock, and exchange data with enterprise systems. [Vendor onboarding](https://virtocommerce.com/features/vendor-onboarding) · [Vendor Portal](https://virtocommerce.com/portal/vendor) | Validate file or feed items, match to the exact SKU, route ambiguous matches for review, and reprocess only affected items. Name the owner of prices and stock for each connection. A delayed feed or retry cannot silently overwrite a newer admitted revision. |
| Content quality and listing approval | Bulk quality checks, seller product moderation, and a State Machine for publication requests. [Vendor onboarding](https://virtocommerce.com/features/vendor-onboarding) · [Publication request release notes](https://www.virtocommerce.org/t/virto-s-release-notes-june-2025/796) | Route changes by category, market or completeness, request corrections, then publish through Listing at the admitted revision. Product owns catalog eligibility and Listing owns seller offer visibility. Test source revision changes, seller suspension and channel exclusion during review. |
| Multiple offers per product | Multiple vendors can offer the same product with separate prices and stock. [Solution configurator](https://virtocommerce.com/solution-configurator) | Resolve the product and variant, find eligible offers for the buyer context, and use a selected offer in the next step. Verify distinct offer identities, current stock and terms, and the outcome when a seller becomes ineligible. |
| Assortments and B2B buyer access | Account-specific catalogs, contract pricing, corporate roles and quote requests. [Multi-vendor marketplace](https://virtocommerce.com/marketplace/multi-vendor/) · [B2B procurement](https://virtocommerce.com/marketplace/procurement-marketplace) | Route account or contract onboarding, publish a review task or send a quote for approval. Channel, Pricing and the business owners enforce visibility and admitted commercial terms. Test a contract or marketplace channel changing before checkout. |
| B2B quote and purchase approval | Buyers request quotes and suppliers or operators process them. B2B checkout can apply purchasing approval and spending limits. [Quote requests](https://virtocommerce.com/features/quote-request) · [B2B procurement](https://virtocommerce.com/marketplace/procurement-marketplace) | Support a request, revision, quote approval, validity window, and conversion to checkout through the admitted owner. Verify that an approval for a previous quote cannot authorize a changed quote and identify the actual RFQ and approval owners before planning. |
| Multi-seller checkout and allocation | One customer checkout can split items by seller. The operator sees the full order while each vendor sees its share. [Commissions and seller payouts](https://virtocommerce.com/features/marketplace-commissions) | Use Order and Allocation references to start correctly scoped steps for each seller. Confirm that every line is assigned once under the accepted result and a duplicate event cannot create a second seller task or supplier purchase. Decide which failures block checkout and which open a downstream exception. |
| Vendor order fulfillment | Vendors can confirm, pack, and ship their assigned items. The visual editor demo shows the vendor being offered the defined transitions. [State Machine demo](https://virtocommerce.com/features/data-visualization-workflow) · [Solution configurator](https://virtocommerce.com/solution-configurator) | Configure seller acknowledgment, shipment deadlines and escalation. Order and Fulfillment authorize commands and report confirmed outcomes. Test one seller shipping while a second seller is delayed, and a seller cancellation racing with shipment. |
| Buyer order view across seller outcomes | Customer order status can update as related seller orders change. [Order status release notes](https://www.virtocommerce.org/t/virto-s-release-notes-july-2025/798/1) | Decide how an owner derives buyer-visible progress from seller portions, including partial shipment, partial cancellation and disputes. Test out-of-order and duplicate results. The buyer sees progress and actionable exceptions with appropriately scoped details. |
| Contextual communication and escalations | Vendor and operator exchange messages and files linked to a product, offer, or order. [Vendor communication](https://virtocommerce.com/features/vendor-communication) | Request corrections in the context of the application, offer or order, escalate overdue responses, and route notifications by role. Verify access to messages and attachments and define how a response resumes the exact waiting case. |
| Order changes, returns and refunds | Virto's OMS supports order changes, shipments, returns and refunds. [Order history and fulfillment](https://virtocommerce.com/features/order-history-fulfillment) | Define the marketplace case separately: route a return for specific lines to the corresponding seller, await inspection, and request a refund through the owner. Verify partial quantities, seller isolation, late confirmation, and linkage to the original allocation and financial adjustments. |
| Commission configuration | Default and exception rates by seller, seller group, category or product. [Commissions and seller payouts](https://virtocommerce.com/features/marketplace-commissions) | Commission owns rule precedence and calculation. The operator can review or approve a proposed rule, and Automation can route disputes or anomalies. Test effective dates and explain which version applied to each allocation. |
| Seller settlement and payout | Virto provides seller order and commission data. Payout is performed through the marketplace's payment provider. [Commissions and seller payouts](https://virtocommerce.com/features/marketplace-commissions) | Balance, Payout, Payment and Accounting own monetary operations and evidence in their respective scopes. A process can route a hold, approval, or reconciliation. Test that a missing provider response does not become a confirmed payout or cause a second transfer. |
| Operational oversight | Operators track marketplace operations and sellers track their own sales and order performance. [Marketplace capabilities](https://virtocommerce.com/marketplace/) | Give operators views of stalled onboarding, unreviewed offers, delayed seller deliveries, and unsettled exceptions. Show authorized seller-level views and connect an alert to the exact domain record and run. Measure time to first approved listing, exception age, and incomplete seller deliveries. |
| Enterprise integration and procurement | Connect ERP, PIM, and CRM, with PunchOut support for purchasing through an existing procurement system. [Marketplace capabilities](https://virtocommerce.com/marketplace/) · [PunchOut catalogs](https://virtocommerce.com/features/punchout-catalogs) | Bind approved connectors per seller or operator, correlate supplier orders and external callbacks, and reconcile conflicting updates. Check idempotency and isolation under repeated imports, lost responses and binding withdrawal. |

Virto documents multi-vendor retail, B2B procurement and group purchasing,
services, and circular or resale marketplaces. Validate the shared templates
against the different business models. For retail, test one basket across two
sellers. For procurement, test a buyer's contract and an approval before a
purchase. For services, check who owns capacity and acceptance of delivery. For
resale, check condition grading, returns, and permitted relisting. The last two
are discovery cases and require their own domain readiness and scope review.
[Virto marketplace models](https://virtocommerce.com/marketplace/)

Two complementary examples exercise the proposed editor:

1. **Seller to first listing.** A seller applies, the operator requests
   corrections, the seller responds, and the approved seller submits an offer.
   The same editor can route both cases. A seller approval does not publish an
   offer and an offer approval still depends on current eligibility.
2. **One order, two sellers.** Checkout produces a confirmed order and line
   assignments. Seller A ships and seller B misses its deadline. The operator
   can route the exception, see the buyer-facing result, and request an
   authorized partial resolution. Repeating a seller signal must not duplicate
   fulfillment, refund, balance, or payout effects.

## Process editing inside business modules

An authorized administrator opens **Orders → Settings → Business processes**
or **CRM → Settings → Pipelines / Business processes** to view and edit diagrams
in context. The module shows its active rules, available templates, drafts,
and published versions. The administrator can preview a change against sample
data, publish it there, and see when the change takes effect. These flows are
available in both admin clients without navigating to the central Automation
workspace. That workspace can govern cross-module scenarios, connections, and
shared templates. An Automation-owned scenario opened from a domain workspace
is the same scenario and draft shown centrally.

| Where | What the business can change | What the module decides |
| --- | --- | --- |
| Orders settings | Edit supplied diagrams for order review, approval thresholds, approver assignment, escalation, exception routing, and returns at published decision points. Add follow-up actions triggered by order events. | Order defines the decision points, the allowed operations there, and required evidence. Payment and Fulfillment confirm their own effects. Settings show which diagram applies and what happens when a required decision is unavailable. |
| CRM settings | Design multiple sales pipelines with their own stages, transitions and required fields. Build additional business processes from a template or a blank diagram, such as lead assignment, discounts, reminders, onboarding and renewals. | Deal owns pipeline definitions, stage authority, and reporting. User-authored Automation scenarios can react to admitted facts and invoke published actions after each authorization check. |

Reuse the visual authoring experience for both owner-held definitions and
Automation scenarios. A pipeline edit publishes through Deal, while a scenario
edit publishes through Automation. Domain settings expose only operations
admitted for that module, record type and user. Show whether a change applies
to new cases or requires an explicit migration of active cases. Module settings
availability and runtime dependency selection are evaluated separately under
the published composition and ownership contracts.

### Default diagrams and custom steps

Show the supplied business flow immediately, including owner operations,
decision points, and places where the administrator may attach a condition,
human task, owner action, or integration. Keep the built-in version available
for comparison. **Restore defaults** prepares a draft from the current built-in
version and shows the affected rules before publication. Publishing applies to
new cases, preserves history, and leaves running cases on their bound versions
unless an explicit migration is supported. Preserve required owner checks when
changing the default version or removing a custom step.

| Example | Configurable behavior | Required business outcome |
| --- | --- | --- |
| Cart to order with manager review | Show cart, checkout, and order creation in the default diagram. At the checkout decision point, add manager review for selected products or amounts, with approval, rejection, and expiry paths. | Adding an item leaves it in the cart. Checkout starts when requested and can show that approval is pending. Commerce validates the current cart or admitted checkout revision before proceeding, and Order creates the order through its normal contract. Material changes require a new decision when applicable. |
| Automatic order from a supplier or reseller | At a supported point in the order flow, attach a ready integration or a custom scenario to request purchase for qualifying items. Define what should happen when the supplier accepts, rejects, or fails to confirm. | A separate supplier purchase has its own reference and outcome. A timeout may leave an unknown result for reconciliation. Repeating a notification or approval cannot place the same purchase twice. |
| CRM configured from an empty workspace | Start with a blank pipeline and configure stages, transitions, supported custom fields, assignments, follow-ups, and integrations. Create several independent pipelines and related processes. | The CRM owner retains contact and deal identity, permissions, and stage history. If a customer needs entirely new record types or workspaces, identify their owner and field, permission, and reporting contracts as separate requirements. |

The same diagram can show a transition observer, a synchronous admission rule,
and an asynchronous step that waits for a result. Label their timing and failure
behavior so a notification can never be mistaken for a required approval, and a
supplier request can never be mistaken for supplier confirmation. The module
that owns each operation publishes the available extension points, their input
and result types, and behavior when a custom process is disabled or unavailable.

### Catalog and checkout by storefront

An operator can use the same product catalog for different storefronts. The
operator configures the primary product action in Page Builder, selects the
business behavior offered by the storefront, and uses Automation to manage
steps around that behavior. The action label, such as **Buy** or **Submit a
request**, is separate from its target. Preview and publish the label, action,
and success or error messages together for the selected channel and locale.

| Storefront behavior | Primary action and recorded outcome |
| --- | --- |
| Browse only | Browse item details and hide the purchase action, or offer a link to contact staff. No order attempt is admitted on this storefront. |
| Request collection | Open a form with a validated product or variant reference and optional quantity. Forms records a request and returns an acknowledgement. An Automation branch can add a row to a private Docs register, create a task, or send a notification. This path can run without Cart, Order, or Payment. |
| Assisted sale or quote | Submit a request for staff to qualify, estimate, or approve. Persist quotes or commercial commitments through the admitted owner and allow a later explicit conversion to an order where enabled. |
| Full checkout | Start the admitted Commerce checkout and configure optional rules around cart review, approval, commitment, payment and fulfillment through published insertion points. Show the actual result to the buyer. |

For example, a visitor opens the hoe product page and presses **Submit a
request**. Forms accepts the selected variant, quantity and minimum contact
details and records the submission time. Automation uses its reference to
update an operator-only document with the name, item, date and request link.
Forms is authoritative for the submission and the Docs entry is a derived
register. A repeat of the same admitted submission cannot add a duplicate row.
An unavailable document writer leaves the accepted request visible in Forms
and reports the downstream failure to staff. Sensitive fields exposed to Docs
or messaging follow the intended audience and retention rules.
[Forms owner guide](../../rustok-forms/docs/README.md) ·
[Docs owner guide](../../rustok-docs/docs/README.md)

Page Builder controls presentation and binding to a supported storefront
action. Admission uses trusted channel context and checks product eligibility
and caller authority at the owner. Commerce controls checkout admission when
checkout is present. A request-only channel should stay request-only for
direct checkout calls as well as for rendered pages. An explicit conversion
through an authorized sales path is a separate business operation. A change
in storefront behavior preserves admitted prior work under its owner contract.
Test two channels using the same variant, one accepting requests and the other
executing normal checkout.
[Page Builder owner guide](../../rustok-page-builder/docs/README.md) ·
[Commerce owner guide](../../rustok-commerce/docs/README.md)

At each supported checkout insertion point, show what state is already
committed and what the operator can configure. Examples include a check before
starting checkout, a durable approval before creating an order, and a supplier
call or message after order creation. If a required approval waits, it resumes
against the admitted order or cart revision and checks current facts when
required. Long waits and external calls need an explicit owner handoff at a
transaction boundary. Start with the business outcome and use the
[checkout invariants decision](../../../../DECISIONS/2026-10-07-checkout-operation-invariants-owned-by-rust.md)
when evaluating any new insertion point.

### Storefront response after an action

Let an administrator choose a reusable Page Builder dialog, inline message, or
confirmation page for each supported outcome of a storefront action. The
administrator configures texts, available data fields, images and links in
Page Builder and binds the response to the action outcome in the visual
configuration. A ready-made confirmation template can be reused across form
submissions, assisted sales, marketplace applications and full checkout.

| Confirmed outcome | Example response |
| --- | --- |
| Forms accepted a product request | Open a dialog with a thank-you message, selected product, request reference and a link back to the catalog. |
| Commerce confirmed order creation | Show the order reference and a permitted next action, such as opening the order or continuing to payment when supported. |
| Further approval or confirmation is pending | Show that the request was received or accepted for review and display the next step, with a status link when authorized. |
| Owner rejected the input or could not confirm the outcome | Show the allowed error or pending state. Preserve the entered data where supported and avoid presenting an attempt as an accepted request. |

The initiating storefront renders the response using the current, authorized
outcome of that submission. A background Automation run can update a visible
status or notify the buyer through an admitted channel. It does not control an
arbitrary browser session. The buyer sees an accurate acknowledgement even if
an optional downstream operation, such as the Docs register, is delayed.
Validate field visibility, keyboard dismissal and focus restoration for a
dialog, and a confirmation response through the ordinary form path. Verify
the published behavior on both storefront clients as well as the admin preview.

## CRM scope decision

Deal is the natural test of a reusable lifecycle editor. It already has a
domain owner and a target contract for stage transitions under the
[CRM/ERP decision](../../../../DECISIONS/2026-10-12-atomic-crm-erp-accounting-architecture.md).
The [Deal owner guide](../../rustok-deal/docs/README.md) currently describes
event descriptors for future transactional publication. Treat reliable CRM
events, suitable transition APIs, and matching client surfaces as pilot checks.

Define two operator tasks separately:

1. Configure the sales pipeline itself, including stages and transitions.
   Evaluate whether Deal should own a pipeline definition edited through
   reusable visual components. A direct edit or API action must apply the
   same published rules as an Automation action.
2. Configure business processes around the pipeline, such as lead routing,
   an approval before quote release, or reminders after inactivity. Automation
   authors the process. Deal still commits and reports stage changes.

Evaluate stage removal or reordering with open deals, defaults for existing
tenants, custom fields, reporting by stage history, and publishing during
active runs. Show how a pipeline stage and a process step appear on the same
deal without creating two authorities for its stage. Decide owner by owner
which lifecycles merit configurable rules.

## Cross-domain use cases to test before choosing a design

| User goal | End-to-end example | Question it forces the design to answer |
| --- | --- | --- |
| Take one submission through to a business result | Web form → qualify lead → approve quote → request invoice → notify customer | How are multiple subject references and decisions correlated when each module controls its own record? |
| Operate a long-running lifecycle | Seller onboarding → request documents → approve seller → review first listing | Which stage belongs to the seller or listing and which progress belongs to the process? How does the participant see pending work? |
| Coordinate a release across parallel work | Edit article → review translations and assets → approve exact revision → publish | What must join, what may be waived, and what needs review again after a revision change? |
| Synchronize records with an external system | Import customers from CRM, export accepted changes, flag competing updates for review | Which side owns each field? How are remote IDs, repeated pages, conflicts, and event loops handled? |
| Process a large batch without losing partial results | Scheduled catalog feed → validate items → apply allowed updates → report exceptions | What are the concurrency and rate limits? How are per-item receipts used to resume or retry a subset? |
| Recover an exceptional case | Order return → wait for receipt → request refund → reconcile missing confirmation | How does the operator distinguish a rejected action from an unknown result and close the case with evidence? |
| Manage a recurring obligation | Open internal review quarterly → collect responses → escalate missing responses → archive evidence | Which calendar and deadline rules apply? When may recurrence start an independent case while the previous one remains open? |

These cases also cover future workloads such as IT service requests, contract
renewal, partner onboarding and periodic compliance review. Add a domain row
when a real owner, user, or policy introduces behavior the existing cases do
not exercise. Confirm requested behavior with process owners before making
binding product or rollout commitments.

### Product launch, forum discussion, and Telegram announcement

An administrator adds Sugar Baby watermelon seeds to the catalog and configures
the launch scenario in Automation. The trigger distinguishes product creation
from publication. Creation can start editorial work or notify an internal
team. A public announcement waits for an eligible published product and, if
the message links to the discussion, a visible Forum topic. Product already
emits separate creation and publication events. Confirm the selected trigger,
owner reads and destination before accepting the scenario.

1. **Load the product.** Use its stable Product reference and read the
   authorized title, description, category, locale, and current link. Resolve
   the Forum category with a configured taxonomy mapping, such as the catalog
   category for watermelons mapped to the corresponding forum category. An
   agent can suggest a mapping if policy permits. Ask an editor to resolve an
   unknown or ambiguous category before publishing there.
2. **Prepare and create the topic.** A drafting agent uses the admitted product
   fields to prepare the first post. Forum applies its author, category,
   visibility, and moderation rules when publishing. Associate the topic with
   the Product reference and enforce one topic per configured product, forum
   destination and locale when the same trigger is delivered again. Specify how
   a subsequent product update or explicit second discussion starts new work.
3. **Seed the discussion.** After the topic is available to its intended
   audience, named agents can add bounded, attributed replies, for example a
   cultivation FAQ and a seed-starting checklist. Apply the Forum review policy
   and show generated authorship. The replies should convey product information
   and questions without inventing buyer experiences. Attribute agent actions
   under the [agent principals decision](../../../../DECISIONS/2026-07-13-agent-principals-and-owner-owned-workflows.md).
4. **Send the announcement.** An internal product-created alert can run in a
   separate branch. An announcement that includes the discussion link starts
   after topic publication and can proceed while replies are prepared. The
   message maps admitted fields from the Product and Forum results. If Telegram
   is unavailable, report notification status independently of the confirmed
   topic and apply the provider's retry or reconciliation rules.

**Configure the connection from the block.** The Telegram action offers
**Select connection** and **Add connection**. The integration owner contributes
the connection form to the Automation editor. An authorized administrator
creates or selects a bot connection, chooses and validates a channel, and
saves the owner record without leaving the diagram. That same record appears
in the integration settings with its channel binding. The scenario stores a
reference to the connection and destination, plus its own message template.
The integration owner manages secret storage, token replacement, access and
revocation. Secret values never enter scenario exports or execution context.
Opening the connection from either surface must show the same saved result.

Validate duplicate product events, an unknown category, moderation denial,
revoked bot access and delayed delivery acknowledgement. Verify that the
sequence can produce one linked topic, attributed replies, and the intended
announcement. Both admin clients must let the administrator set up or select
the integration in place. The current Automation notification step requires
a registered sender, and this scenario has no verified Telegram integration
or Forum automation composition in the current baseline.

## Platform capability benchmarks

This comparison uses documented examples. Each row identifies the behavior
that transfers to a RusToK requirement and the boundary to verify in our own
scenario. Product tiers, installed applications, and permission setup can
affect availability. A product that demonstrates one operation has only
provided evidence for that operation.
The [platform use-case catalog](platform-use-cases.md) provides the detailed
Virto Commerce inventory and comparable lists by platform.

| Capability to compare | Documented reference behavior | RusToK requirement or question |
| --- | --- | --- |
| Edit a supplied process or start from a blank canvas | Creatio ships sales processes from leads to orders and a visual Process Designer. [Standard processes](https://academy.creatio.com/guides/creatio-apps/overview/creatio-artifacts-overview) · [Process Designer](https://academy.creatio.com/guides/no-code-customization/8.3/bpm-tools/business-process-setup/process-designer) | Ship usable default diagrams. Verify that an administrator can edit and publish from domain settings, test the change, and restore a default as a new version. |
| Configure stages and enforce transitions | Zoho CRM Blueprint configures required inputs, role-scoped transitions, automatic transitions and after-transition actions. Its order tutorial models a CRM order record. [Blueprint design](https://help.zoho.com/portal/en/kb/crm/process-management/blueprint/articles/design-a-blueprint) · [Order example](https://www.zoho.com/crm/tutorials/blueprint/order-management.html) | Define what each owner lets users configure. Show available transitions in the record workspace and check the same constraints through operator, API, and automatic entry points. |
| Keep distinct lifecycles inside one business process | commercetools names separate state types for orders, individual order lines, payments, and three phases of quoting. Virto models customer and seller order state separately. [commercetools state types](https://docs.commercetools.com/api/projects/states#statetypeenum) · [Virto order state changes](https://www.virtocommerce.org/t/virto-s-release-notes-july-2025/798/1) | Define which owner holds each state and how confirmed child outcomes affect a parent. Test partial shipment or returns and check that a quote revision or failed payment cannot advance an unrelated workflow. |
| Model a custom CRM workspace | Creatio offers data and UI designers. Bitrix24 Smart Processes can start from scratch with their own stages, pipelines and automation. [Creatio no-code tools](https://academy.creatio.com/guides/dev/development-on-creatio-platform/architecture/development-in-creatio/no-code) · [Bitrix24 Smart Processes](https://helpdesk.bitrix24.ru/open/18913884/) | Define the separate scope for CRM pipelines, custom fields and forms, related records, and entirely new record types. Establish authority and reporting requirements for each. |
| Mix CRM, task, notification, and integration blocks | Bitrix24's node editor supports conditions, branches, tasks, and CRM actions. Salesforce Flow can use connectors or configure an HTTP callout. [Bitrix24 node editor](https://helpdesk.bitrix24.ru/open/27455366/) · [Salesforce Flow integrations](https://help.salesforce.com/s/articleView?id=sf.flow_build_data_integrate.htm&language=en_US&type=5) | Publish typed module actions and integration steps in one editor. Verify input mapping, tenant credentials, failure branches, and whether the administrator can compose them without adding a module. |
| Discover contributed operations | Virto Commerce modules explicitly register entity types and custom state actions. Dataverse exposes business actions through Power Automate. Salesforce lists eligible invocable actions from managed packages in Flow Builder. [Virto registration](https://github.com/VirtoCommerce/vc-module-state-machine/blob/dev/docs/03-entity-types.md) · [Dataverse actions](https://learn.microsoft.com/en-us/power-automate/dataverse/bound-unbound) · [Salesforce package actions](https://developer.salesforce.com/docs/platform/api-action/guide/actions-obj-apex.html) | Define how a module contributes an editor block once and how a tenant discovers and uses it from unrelated scenarios. Verify an independently authored contribution through the same supported path as a built-in contribution. |
| Wait for human approval before an owner operation | Salesforce Order Management documents approval before creating the order record in its fulfillment example. Odoo Studio can require approval for a button action. [Salesforce fulfillment example](https://help.salesforce.com/s/articleView?id=om_fulfillment_processes_and_flows.htm&language=en_US&type=5) · [Odoo Studio approvals](https://www.odoo.com/documentation/19.0/applications/studio/approval_rules.html) | Verify the exact boundary in Commerce or Order. Show where a buyer or operator waits and prove that direct owner calls apply the rule. A documented button or back-office flow alone provides no evidence about storefront or API enforcement. |
| Distinguish actions during a transition from reactions afterward | ERPNext documents synchronous and asynchronous transition tasks. Shopify Flow performs actions from events and B2B checkout can use a separate draft-for-review setting. [ERPNext transition tasks](https://docs.frappe.io/erpnext/workflow-transition-tasks) · [Shopify Flow actions](https://help.shopify.com/en/manual/shopify-flow/reference/actions) · [Shopify B2B review](https://help.shopify.com/en/manual/b2b/checkout-and-orders/draft-orders) | Label the timing and failure semantics on the diagram. Test separately whether a step can block a business operation, suspend it for a decision, or only react to an operation that already committed. |

## Capabilities derived from the scenarios

| Capability | Need demonstrated by the matrix | Observable acceptance |
| --- | --- | --- |
| Trigger, correlation, and scope | Forms, CRM, callbacks, time windows, recurring jobs | Manual, event, webhook, and schedule starts have explicit tenant and subject scope. A duplicate start or stale response cannot advance unrelated work. |
| Record selection and read blocks | Select a product in a draft, resolve an incoming SKU, or find matching counterparties | An editor reference, launch parameter, and run-time query have explicit binding times. Exact lookup, ranked search, and bounded selections expose different outcomes. Missing, ambiguous, forbidden, and unavailable results have distinct behavior. |
| Conditions and data mapping | Editorial routing, amount limits, lead qualification, external payloads | Explain which branch matched and why. Missing fields, currency, and invalid input have defined behavior. Check the full plan before activation. |
| Actions and connectors | Owner commands, external APIs, notifications, AI and scripts | Discover permitted operations with versioned inputs and outputs. Verify current authority, binding availability, credential scope, and stable effect identity at dispatch. |
| Connection setup inside a block | Add a Telegram bot and channel without leaving a Product-to-Forum scenario | Render the integration owner's form in both admin clients. Saving creates one connection visible in the integration settings. A run holds only an admitted reference. Test invalid credentials, missing permissions, rotation, and withdrawal. |
| Persistent state and transitions | CRM and seller pipelines, returns, support and editorial cases | Represent state, event, guard, action, and exit outcome. Re-read authoritative facts where needed. A result attributed to an earlier step or revision cannot advance the current decision. |
| Human work | Approval, request for changes, escalation, appeals | Route to a person or role, show pending work in domain context, and record decision, authority and reason. Concurrent decisions, late signals, and a timeout have a defined winner. |
| Timers, rework, and cancellation | Reminders, SLAs, waiting for counterparties or documents | Recover a wait after restart, handle timeout and cancellation, and make loops explicit and bounded. Timer and deadline behavior is visible to operators. |
| Parallel and reusable work | Multi-locale release, partial fulfillment, independent reviews and shared subprocesses | Define join policy, partial failure, child cancellation, and multi-item limits. Carry this as a target requirement pending owner examples and design evidence. |
| Authoring and release | Tenant-specific policies updated while work is open | Both admin clients support an equivalent draft, validation, safe preview, publishing and version history. Existing runs stay bound to a published version unless an explicit migration is supported. |
| Domain work surfaces | Editors, salespeople, support agents, finance operators | Show the relevant task and history in the owning workspace. Each action rechecks the actor and resource. Separate approval, editing, publication, and operation permissions. |
| Editing in domain settings | Order policies and CRM pipelines or scenarios | In either admin client, open module settings, inspect the active diagram, edit and publish it without switching workspaces. Reopening the same scenario centrally shows the same draft and published version. |
| Default diagrams and insertion points | Default checkout with custom manager review or supplier integration | Start from the supplied flow, attach a step at an admitted point, preview the new route, publish, and restore the default through a reviewed new version. Verify required owner checks and existing runs through both changes. |
| Storefront action binding | Same catalog serving lead collection and direct sales | In both admin clients choose the product CTA and the admitted behavior. A guest request creates one Forms receipt and a private Docs entry while a regular checkout channel still creates an Order. A direct checkout request cannot bypass channel admission. |
| Configurable storefront confirmation | Request accepted, order created, approval pending, or rejected submission | Choose and edit a reusable response template for the action. Verify authorized fields and distinct status messages on both storefront clients. The accepted response remains accurate when optional background work is delayed. |
| Observation and recovery | Delivery ambiguity, missed deadlines, policy disputes | Explain path and outcome with traceable owner receipts in the Workflow journal. Protect sensitive details. Recover or reconcile effects with operator evidence and no blind side-effect replay. |
| Ownership and portability | Different module sets, third-party modules, tenant disablement | A second authorized tenant and native Workflow processes keep working when Automation is withdrawn for one tenant. Test missing, incompatible and revoked providers and use the supported composition path. |
| Lifecycle policy | Mandatory publication and spend approval, selected domain stages | An owner can enforce the published policy across its manual, API, and automatic entry points. Define unavailable-policy behavior and what happens to previously authorized work. |

### Publishing history and rollback

Keep drafts separate from immutable published revisions. Both admin clients
show the revision currently active for a scope, the publisher, publication
time, change description, and the changes from another selected revision.
Inspect a past revision, restore it into a draft for editing, or restore it as
a new publication after checking the required bindings and active policy.
The existing [linear Automation editor](../admin/README.md) already exposes
scenario history and version restoration. Graph publication and rollback
follow the target behavior below.

For example, versions 1 and 2 worked, and version 3 introduced a bad supplier
step. **Restore version 1** validates the saved definition and publishes it
as version 4, linked to version 1 in history. Switch new admissions to version
4 as one publication operation. If an action is unavailable, or another
operator published a version in the meantime, report the cause and leave the
currently active version intact until an operator resolves the issue. Show the
effective revision in the execution history and in the process attached to a record.

Executions already admitted under version 3 retain their pinned plan. Let the
operator inspect affected waiting runs and use authorized pause, cancellation,
or recovery where supported. Reissuing a notification or correcting an order
or supplier purchase requires its own owner operation. A rollback restores
configuration and resolves references against current bindings. Credentials,
revoked rights, and previous external effects follow their respective owners.
**Restore defaults** follows the same publication path with the built-in
definition as the source. Use both admin clients to verify the revision switch,
an in-flight wait, a dispatch with acknowledged effects, and a rejected
restore caused by a missing provider.

### Catalog of module contributions

A module can opt in by publishing business events, read operations, commands,
and explicit decision points for its own business processes. The editor builds
its catalog from compatible contributions bound in the running deployment and
admitted for the tenant. A block describes its owner, stable identity, version,
input and output schemas, and effect behavior. Allow an administrator to map
compatible values between blocks and branch on supported outcomes. Domain
settings present relevant insertion points and offer compatible contributed
blocks from other modules and external integrations.

Discoverability is distinct from permission to execute. An existing draft or
run can report an unavailable action with its owner and reason. Admission and
dispatch check current scope and provider availability. The owner authorizes
and executes the command using the same published business contract as other
consumers. Its embedded or supported remote binding determines the transport.
Endpoint existence alone conveys neither the business contract nor the right
to expose an endpoint as a block. An owner-controlled decision point has its
own contract, including the behavior when a required decision cannot be made.

An end-to-end acceptance case starts from an Order event, passes the order
reference and authorized fields to a Deal action, and uses the returned deal
reference in a Telegram notification. Then install and enable an independently
contributed action using an approved composition path. Verify that both admin
clients can find and use it without supplier-specific editor or executor code.
Withdraw the contribution for one tenant and verify the affected run reports
the missing binding while a second enabled tenant can still execute it.

### Working with records and search

Show three ways to supply a field in a block. The administrator can select a
record while editing the diagram, the operator can supply it when starting a
run, or the run can take it from a trigger or a previous step. A selected
record is stored by its stable identity and checked when used. For example, a
supplier file supplies a SKU at run time, whereas a rule for a specific product
can store the selected variant reference at publication.

Keep exact owner lookup, ranked search, and filtered lists distinct. An exact
lookup can return a record or a missing result. A ranked search helps people
choose among matches. A list operation declares the maximum result size and
how processing is paged. An ambiguous result needs a configured disambiguation
or review path before a side effect. The interface preserves the owner's
disclosure rules for inaccessible records. Apply tenant, actor, channel, and
locale constraints wherever the owning contract requires them. Pass the
minimum required fields to each block and keep restricted fields out of previews,
execution diagnostics, and external mappings unless explicitly authorized.

For example, a catalog import can resolve an incoming SKU, write a task for
an unmatched or ambiguous item, and request a permitted update for a confirmed
variant. The write operation rechecks its current preconditions. A candidate
found through search, or a snapshot read before an approval, cannot by itself
authorize the write after the record changes. Use the [Product read contract](../../rustok-product/ports/src/ports.rs)
and the [Search owner guide](../../rustok-search/docs/README.md) to check
operation availability. Automation block publication is a separate contract.

## Product decisions to validate

| Decision | Example and acceptance case |
| --- | --- |
| Which published rule applies | Two admins configure approval on the same checkout point, one for a channel and one for a customer group. Show which version, scope and rule applies to a sample order. At a point with a single decision, detect overlaps and resolve them by the owner-defined priority or reject ambiguous publication. For independent reactions, identify which ones can run together. |
| What happens when an input changes | A manager approves an order, then the cart contents or amount change. Explain whether the approval remains valid for that operation and request reapproval when required. A shorter or newer path in another version alone does not transfer an old approval. |
| Where staff finish the work | From an order or deal, see who owns the pending action, what it needs, the deadline, and the next possible steps. Provide a role-scoped view of pending work across records and decide whether existing task surfaces can serve it. Exercise reassignment, rejection, request for changes, and a deadline racing with a decision. |
| Who may author, publish, approve, and execute | An editor can propose a rule without publishing it. A manager can approve an assigned case. A background run uses an explicitly delegated identity for unattended actions, and published credentials and grants are checked when used. Test role withdrawal during a wait. |
| How an admin tests against realistic inputs | A side-effect-free preview uses sample or authorized data, records the rules that matched, and shows proposed commands and destinations. Mark mocked responses and untested conditions. Run real connectors against a test destination as a separate action. Compare the draft with the active version before publication. |
| How an admin rolls out or stops a change | Identify affected channels or records, run the new rule on a limited scope when needed, pause new admissions, and inspect waiting or already dispatched work separately. Restoring an earlier version affects future admission. Any correction to an issued purchase, sent message, or owner transaction follows its published recovery operation. |
| How an operator resolves failure | When a supplier has not confirmed a purchase, show whether the step is waiting, failed, or needs reconciliation. Allow authorized action according to available evidence. Verify that retrying a permitted step cannot recreate the earlier confirmed purchase or notify the wrong recipient. |
| How multiple scenarios interact | Order notifies CRM, and a CRM update could trigger another Order action. Identify what started the chain, detect disallowed recursion, and use explicit bounds and a business effect identity for allowed loops and repeated inputs. Handle bulk input or explicit backfill separately from live activation. |
| How routine rules and reusable processes stay manageable | Compare a simple rule form or decision table for thresholds and approvers with the visual diagram for sequencing, waits and integrations. Test whether an administrator can change a threshold and safely reuse one approved subprocess in two flows. Decide version binding, inputs and outputs before offering shared subprocesses or template import. |
| How configuration moves between environments | Import a definition with a missing module, an older action version, references to records, or an unbound connection. Validate dependencies, require destination-specific bindings, and keep secrets outside exported definitions. Report missing or incompatible entries before activation. |

These examples describe candidate product behavior. They guide scope and
acceptance before choosing storage, runtime semantics, or a specific task UI.
Use owner contracts to distinguish configuration errors, legitimate business
rejections, and unavailable dependencies in the editor and run history.

## Acceptance criteria

These criteria apply to the product target and to each pilot within its
declared scope. Choose numerical budgets from the expected deployment and
operator workload before implementation. Architecture review establishes the
request path, isolation and failure behavior first. Runtime evidence verifies
the resulting guarantee under representative conditions.

| Criterion | Acceptance evidence |
| --- | --- |
| High load and scalability | Under a defined sustained rate and peak burst of orders, events, and concurrent runs, record order and Automation throughput, error rate, queue age and resource use. Apply worker and per-tenant concurrency limits and bounded queues or admission. A bulk importer or slow integration cannot exhaust checkout capacity or indefinitely starve another tenant. Increasing executor capacity improves the admitted background workload within storage and provider limits. |
| High speed | Compare p95 and p99 storefront response times against the standard checkout with the same business inputs, data scale and deployment resources. With Automation present and no synchronous custom step, demonstrate zero extra Automation-related database queries, network calls, and Workflow starts on the checkout request path. Keep standard throughput and response times within the agreed budget and measured variability. |
| Low added latency | Reuse committed domain events for background reactions. Validate and prepare versioned runtime plans at publication and reuse them during dispatch. Measure owner response, event-to-start delay and step execution separately from human waits and external provider latency. At an owner-defined decision point, a synchronous custom check has an explicit time budget. Required long-running decisions record a waiting state and release the request and transaction. |
| Flexibility | An administrator can edit a supplied process in domain settings or assemble a new scenario using published events, typed reads, conditions, human decisions, owner commands and integrations. Exercise preview, publish, restore, and version history in both admin clients. Demonstrate reuse across two domains and a contributed module action usable via the supported extension point without supplier-specific changes in the editor or executor. Test authorization and mandatory domain conditions through the direct owner APIs. |
| Reliability | Demonstrate correct outcomes after duplicate or delayed events, restart during a wait, unavailable providers, a slow or ambiguous external effect, concurrent decisions, revoked permission, and publication or rollback with active runs. Preserve one confirmed business effect where the owner contract supports it. Reconcile unknown outcomes before retrying them. Keep the active version on failed publication and the pinned version for admitted runs. Operators can see the cause and the authorized recovery path. |

Capture three comparable cases: standard checkout with Automation absent,
standard checkout with optional background reactions enabled, and checkout
with a supported mandatory decision. Repeat the first two while background
work is saturated or a provider is slow. Include the published revision,
deployment profile, dataset and tenant distribution, rates and duration,
worker limits, and queue drain time. For database-facing changes, follow the
[platform performance baseline](../../../../docs/architecture/performance-baseline.md).
Acceptance results are scoped to the measured deployment. Separate the
buyer-facing response from the completion time of the business process.

## From product scope to implementation

1. **Build the evidence matrix.** Pair each relevant external pattern with a
   RusToK operator, concrete scenario and desired outcome. Separate documented
   capabilities, unverified behavior, and gaps in existing RusToK contracts.
2. **Define the target product.** Decide which outcomes and editing operations
   to support. Write acceptance cases for both administration clients, the
   normal business paths and the failure paths. Track launch scope separately
   from later capabilities such as custom CRM records, reusable subprocesses,
   and parallel work.
3. **Write the implementation plan against that target.** Inspect the owner's
   actual entry points, select the contracts, and resolve any architecture
   changes through the owning ADRs. Sequence deliverables with evidence for
   each one and use the matrix to trace them back to the required behavior and
   [acceptance criteria](#acceptance-criteria).
4. **Build and validate one end-to-end pilot.** Choose the smallest real scenario
   that tests the main product assumption and can run through the normal
   entry points. Compare actual operator outcomes with the original goals and
   use the result to revise the plan and decide rollout scope.

This document records benchmarks and candidate behavior. Target scope and
implementation sequencing are product and owner decisions that follow review
of the scenarios and executable contracts.

## Architecture questions before implementation

- Which requirements can existing linear plans, addressed signals, and waits
  express? Compare compiling branches into the current contract with adding
  explicit graph execution semantics. Use rework, concurrent decisions, and
  restart as deciding examples. One editor alone does not imply a single
  execution representation for all contributed processes.
- For each case, decide whether the state is an Automation process position,
  an owner-held business stage, or an operator-facing view derived from both.
  Choose the authority before defining storage and mutation paths.
- For each effect and policy, record who can ask, who decides, when the command
  commits, what receipt proves it, what may be retried, and what happens on
  unavailability, revocation, or a version change.
- Validate the same process designs in both admin clients and through owner
  API paths. Check placement of shared tasks and run history against domain
  access and support needs before designing the workspace.
- Keep the current accepted split as the baseline. The current ADR limits
  Automation authoring to linear scenarios and leaves domain state machines
  with their owners. Adopt changes to this boundary through the owning ADR.
  The older CRM/ERP plan uses Workflow as the former authoring module name.
  Use the December decision for current Automation and Workflow ownership.

## Pilot selection after use-case validation

Use a small end-to-end product slice with a named operator, a measurable
manual problem, real owner contracts, and meaningful failure paths. Compare
readiness of the relevant operations before selecting the pilot.

| Candidate | What it proves | What to verify first |
| --- | --- | --- |
| Editorial approval for a Blog revision | Manual decision, rework, deadline, exact revision, and a real publish action. Avoids money effects. | Supported publish boundary, revision identity, owner admission and consistent editor permissions. |
| Form to CRM lead and qualification | Cross-owner integration, payload mapping, deduplication, assignment, SLA, and stage handoff. Stronger coverage of CRM redesign. | Durable accepted-submission event, published Deal creation and transition contracts, idempotency and matching operator surfaces. |
| B2B order exception approval | Policy enforcement before a real business command, role-based authorization, and owner receipts. | One exact Order operation with a real approval seam, and clear behavior for direct API calls and cancellation. |
| Catalog to request register | A Page Builder action preloads a product, Forms accepts a request, and Automation records it in a private Docs register. Proves a lighter commercial mode alongside full checkout. | Product reference validation in form intake, a durable accepted-submission trigger and a supported Docs action. Test repeated submission, unavailable Docs, and checkout access from a second storefront. |
| Marketplace seller approval | A process spans operator and seller views, requests corrections, and executes a Seller command on approval. | Seller application and activation boundaries, revision identity, membership, and isolated operator and seller surfaces. First listing is a follow-up case for testing reuse. |
| Product launch to Forum and Telegram | Owner event, record lookup and taxonomy mapping, bounded agent assistance, Forum publication, and connection setup from the editor. | Confirm Product event and read contracts, Forum create/reply authorization and stable topic association, and a real Telegram connection owner and sender. Prove one linked discussion per intended product and disclose which branches use live providers. |

Use the editorial process as the provisional first candidate. Validate the
same product requirements against the CRM and Order examples before choosing
the pilot. Select the candidate with a real operator need and usable owner
contracts for one read, one human decision, and a confirmed business action.
If the pilot includes a cross-module integration, test that its failure does
not obscure the outcome already confirmed by the owner. A pilot passes when a
real administrator can configure, preview and publish it, operators can advance
and explain it, and the process survives duplicate inputs, restart during a
wait, concurrent decisions, a revoked grant, and publication of a new version
while an old run is active. For any mandatory approval, demonstrate enforcement
through the direct owner API as well. Advanced reuse, bulk work and scoped
rollouts remain candidates for later delivery unless a pilot scenario requires
them. This is an Automation pilot, distinct from the
[Digital Case functional MVP](../../../../docs/roadmaps/platform-delivery.md#functional-mvp).
