# State machine and automation use cases by platform

Public-source survey as of 2026-12-25. This reference supports the
[Automation use-case matrix](use-case-matrix.md). A platform may publish a
finite set of supported object types, a sample library, or an editor that
can be configured for arbitrary projects. Complete lists below refer to the
named source and its scope. Examples, third-party templates, and configuration
possibilities do not establish a prewired first-party implementation.

## Virto Commerce

### Documented State Machine integrations

| Subject | Public evidence and behavior |
| --- | --- |
| Vendor registration request | The Marketplace registration module registers its entity and a custom action that opens seller creation when registration is completed. The onboarding demo covers invitation and vendor-initiated request paths, application review and a portal handoff. [Entity registration examples](https://github.com/VirtoCommerce/vc-module-state-machine/blob/dev/docs/03-entity-types.md) · [Vendor onboarding](https://virtocommerce.com/features/vendor-onboarding) |
| Product publication request | Virto records the migration of product submission for publication to State Machine. This is the review request, with its own lifecycle. The module also illustrates a generic product approval definition. [June 2025 release notes](https://www.virtocommerce.org/t/virto-s-release-notes-june-2025/796) · [Module examples](https://github.com/VirtoCommerce/vc-module-state-machine) |
| Seller order | The demo shows an operator editing stages and permitted transitions, then a vendor confirming and packing their order and marking it ready for pickup. [State Machine demo](https://virtocommerce.com/features/data-visualization-workflow) |
| Customer order | Virto ships a default customer order definition. A customer order can advance based on changes to its related seller orders. This is a separate use of State Machine from processing one seller's share. [July 2025 release notes](https://www.virtocommerce.org/t/virto-s-release-notes-july-2025/798/1) |
| Corporate quote and purchase approval | A corporate buyer submits a quote request from the cart, receives a proposal, and accepts or declines it. Virto explicitly uses State Machine as the foundation for project-configured approval chains by amount, purchasing role, and department. Virto says developers or implementation partners wire the chain to ordering and implement the required rules. [Custom approval workflows](https://virtocommerce.com/features/custom-approval-workflows) |

### Full scenario list from the State Machine feature page

These are use cases Virto presents for visual workflow control. The feature
page establishes the scenario. A project may need owner integration, custom
conditions or downstream services to achieve the outcome.
[State Machine use cases](https://virtocommerce.com/features/data-visualization-workflow)

| Scenario | Behavior to compare |
| --- | --- |
| Multi-level order approval | Route a purchase through sequential or conditional approvals and expose where it is waiting. |
| Exceptional-order review | Route flagged or high-value orders to the back office, allow review and return for correction, and define the next permitted outcome. |
| Order-status automations | Notify by email, Teams or SMS, initiate invoicing or stock reservation, and exchange state with CRM or ERP. Treat the listed downstream tasks as actions triggered by a transition. |
| Vendor onboarding | Collect and verify documents, route decisions, and optionally check a test order before completing onboarding. |
| Returns and refunds | Route a return and its steps through review, receipt and refund as applicable. The [Returns feature](https://virtocommerce.com/features/returns) also describes the separate OMS operations. |
| Bespoke B2B terms | Approve commercial terms or exceptions for a business account. The source presents this as a scenario beyond the specific quote approval chain above. |
| SLA escalation | Escalate overdue work using rules configured in a project. |
| Complaints and quality assurance | Track customer complaints through investigation to a repair or refund outcome. |

Feature documentation also shows entity registration, localized labels, role
and custom conditions, JSON export, and portal actions. Coverage follows the
entity types and actions registered by the implementing modules. The examples
do not establish a complete inventory of customer project deployments.
[Entity types](https://github.com/VirtoCommerce/vc-module-state-machine/blob/dev/docs/03-entity-types.md) ·
[Visual editor](https://github.com/VirtoCommerce/vc-module-state-machine/blob/dev/docs/04-visual-editor.md) ·
[Transition conditions](https://github.com/VirtoCommerce/vc-module-state-machine/blob/dev/docs/05-transition-conditions.md)

### Adjacent Virto workflows worth checking separately

| Area | Documented workflow or feature |
| --- | --- |
| Quote negotiation | Personal pricing requests, files and comments, offer review, revisions, expiry, assignment, reminders and quote-to-order conversion. The quote feature pages describe the business process. The explicit State Machine evidence is the project-configured approval chain above. [Quote requests](https://virtocommerce.com/features/quote-request) · [Conversion to orders](https://virtocommerce.com/features/quote-approval-convert-to-order) |
| Buyer account and delegated purchasing | Company users and roles, account context, delegated purchasing, order tracking and reordering. [Account self-service](https://virtocommerce.com/features/self-management) · [Solution configurator](https://virtocommerce.com/solution-configurator) |
| Catalog and offers | Import and enrich products, check quality in bulk, manage offers, inventory and prices per seller, and configure account- or channel-specific assortments. [Vendor onboarding](https://virtocommerce.com/features/vendor-onboarding) · [Solution configurator](https://virtocommerce.com/solution-configurator) |
| Order services | Split deliveries, pickup, order changes or history, payment operations, documents, returns and refunds. [Order history and fulfillment](https://virtocommerce.com/features/order-history-fulfillment) · [OMS catalog](https://virtocommerce.com/features/category/orders-oms/) |
| Buyer and vendor engagement | Back-in-stock notices, abandoned-cart follow-up, contextual vendor messages, and moderation of reviews after purchases. [Stock alerts](https://virtocommerce.com/features/back-in-stock) · [Cart recovery](https://virtocommerce.com/features/cart-management-recovery) · [Vendor communication](https://virtocommerce.com/features/vendor-communication) · [Product reviews](https://virtocommerce.com/features/product-reviews) |
| Multi-vendor financial operations | Seller commissions by seller, group, product or category. External payment providers handle seller payouts. [Commissions and payouts](https://virtocommerce.com/features/marketplace-commissions) |
| Procurement integration | Contract catalog, buyer roles, and PunchOut from a procurement system. [Procurement marketplace](https://virtocommerce.com/marketplace/procurement-marketplace) · [PunchOut](https://virtocommerce.com/features/punchout-catalogs) |

More detail on marketplaces and a mapping to RusToK owners is in the
[marketplace matrix](use-case-matrix.md#marketplace-and-multi-vendor-capabilities).

## commercetools Composable Commerce

The public States API enumerates nine supported resource types. State
definitions handle permitted transitions. The implementation guide assigns
triggering transitions and implementing their effects to the consuming
application. This is a reference for owner-controlled business state.
[Complete StateTypeEnum](https://docs.commercetools.com/api/projects/states#statetypeenum) ·
[State machines implementation guide](https://docs.commercetools.com/learning-model-your-business-structure/state-machines/state-machines-page)

| Resource | What to compare |
| --- | --- |
| Customer order | Order-level progress such as confirmation, shipment or completion. |
| Recurring order | Lifecycle of the repeat order itself. |
| Line item and custom line item | Per-line state in carts and orders, including a designated return role. |
| Product | Catalog lifecycle separate from ordering and fulfillment. |
| Review | Moderation state, including whether a rating contributes to review statistics. |
| Payment | A custom state on payment status, separate from an order state. |
| Quote request | Buyer's request lifecycle. |
| Staged quote | Supplier negotiation or preparation lifecycle before the quote. |
| Quote | Final quote lifecycle distinct from the request and preparation. |

## Zoho CRM Blueprint

The Blueprint API documents 17 named standard module types plus custom
modules. The full set, grouped by business subject, is:

- **CRM and relationships.** Leads, accounts, contacts, deals, and vendors.
- **Engagement and work.** Campaigns, tasks, events, and notes.
- **Support.** Cases and solutions.
- **Commerce and finance.** Products, price books, quotes, sales orders,
  purchase orders, and invoices.
- **Extensibility.** Custom modules.

The same endpoint exposes available transitions and their required fields. [Blueprint API module list](https://www.zoho.com/crm/developer/docs/api/v8/blueprint-details.html)

The vendor tutorials cover lead handling, deal follow-up with mandatory
qualification and discount checks, and order processing through stock check,
shipping and delivery. A transition can check who is allowed to act, require
fields or a checklist, and start actions afterward such as a task, notification,
record creation or webhook. Additional scenario packs cover education, real
estate, insurance, banking and finance. [Tutorial scenarios](https://www.zoho.com/crm/tutorials/blueprint/overview.html) ·
[Order processing tutorial](https://www.zoho.com/crm/tutorials/blueprint/order-management.html) ·
[Industry sample packs](https://help.zoho.com/portal/en/kb/crm/process-management/blueprint/articles/sample-process-flow-blueprint)

## Microsoft Dynamics 365 and Power Platform

**Business Process Flows** have three documented system examples when Dynamics
365 apps are enabled: lead to opportunity, phone support intake to case, and
the sales process. The guide demonstrates one customer-facing flow crossing
opportunity, quote, order, invoice, and back to deal closure. Different flows
can coexist for the same record. A flow can require users to enter data before
moving a stage forward. Power Automate cloud flows separately provide
event-driven integration and Dataverse business actions.
[Business Process Flows](https://learn.microsoft.com/en-us/power-automate/business-process-flows-overview) ·
[Dataverse actions](https://learn.microsoft.com/en-us/power-automate/dataverse/bound-unbound)

The 27 documented standard Business Process Flow tables, grouped:

- **Customers and selling.** Accounts, competitors, contacts, leads,
  opportunities, and sales materials.
- **Marketing.** Campaigns, campaign activities, campaign responses,
  marketing lists, and social activities.
- **Service.** Cases and entitlements.
- **Orders and catalog.** Invoices, orders, products, price-list items, and quotes.
- **Work and communication.** Appointments, recurring appointments, email,
  fax, letters, phone calls, tasks, users, and teams.
- **Extensibility.** Custom tables. Some standard tables require the
  corresponding Dynamics app.

[Microsoft supported tables](https://learn.microsoft.com/en-us/power-automate/business-process-flows-overview#tables-that-can-use-business-process-flows)

**Business Central** documents built-in approval setup for purchase documents,
sales documents, payment journals, customer cards, and item cards. A request
can hold a document pending approval, be delegated to a substitute, be
cancelled before editing and resubmission, or generate overdue reminders.
This is separate from the user-guided CRM stages.
[Business Central approval workflows](https://learn.microsoft.com/en-us/dynamics365/business-central/across-how-use-approval-workflows)

## Creatio Sales, Marketing, Service, and Studio

The standard-artifacts catalog describes the following product groups
and representative shipped automations. The catalog reports estimates for
the number of artifacts. It does not individually enumerate each artifact.
[Creatio standard artifacts](https://academy.creatio.com/guides/creatio-apps/overview/creatio-artifacts-overview)

| Product | Full capability groups from the catalog |
| --- | --- |
| Sales | Lead capture, qualification, assignment and scoring. Lead-to-opportunity conversion, pipeline progression, opportunity scoring and close. Customer profiles and deduplication. Products and multiple price lists. Orders from opportunities and approval of orders, invoices and contracts. Calls, meetings, tasks and follow-up. |
| Marketing | Multi-step campaigns. Scheduled and event-triggered email. Scheduled or triggered SMS and WhatsApp. Audience segmentation. Form and landing-page capture and attribution. Event registration and attendee handling. Advertising data import and analysis. |
| Service | Case intake, lifecycle and routing. Service agreements, timers and escalation. Knowledge article publication and case recommendations. Omnichannel queues and external self-service. Team calendars and activities. |

Process Designer covers defined workflows. Case Designer covers work whose
next step depends on the situation. Studio can extend fields, relationships
and pages, or create new applications. Integration steps can use registered
external services. [No-code tools](https://academy.creatio.com/guides/dev/development-on-creatio-platform/architecture/development-in-creatio/no-code) ·
[Process Designer](https://academy.creatio.com/guides/no-code-customization/8.3/bpm-tools/business-process-setup/process-designer)

## Salesforce Flow and Order Management

The complete Order Management template types on the referenced page,
grouped by the work they do. License availability and dependencies vary.
[Salesforce Order Management flows](https://help.salesforce.com/s/articleView?id=sf.om_flows.htm&language=en_US&type=5)

| Area | Template use cases |
| --- | --- |
| Intake and tracking | Create an order summary when an order is activated. Create a process exception from a platform event. |
| Pre-fulfillment changes | Cancel an item, apply an item discount, and exchange an item for one of equal value. |
| Returns and refunds | Grant a refund without requiring item return. Run a return merchandise authorization with item return. Issue a credit memo and process refunds when the managed return closes. |
| Exchanges and reshipment | Exchange items after fulfillment with return authorization, including unequal values. Reship a previously fulfilled item. |
| Assisted ordering | Create an order on behalf of a buyer, including items, delivery and payment. |
| Distributed order management | Use the distributed order management flow family for allocation and fulfillment. The documentation groups these flows separately. |

The fulfillment guide also describes intake approval before an order record
is created and an administrator adapting an allocation and fulfillment
flow. Flow Orchestration examples include coordinating an incident between
support and engineering, handing a deal between sales, fulfillment and
billing, and managing a mortgage approval. Published package actions and
HTTP integrations extend which operations appear in the builder.
[Fulfillment process examples](https://help.salesforce.com/s/articleView?id=om_fulfillment_processes_and_flows.htm&language=en_US&type=5) ·
[Orchestration examples](https://trailhead.salesforce.com/content/learn/modules/build-a-flow-orchestration/identify-business-uses-for-flow-orchestration) ·
[Integration actions](https://help.salesforce.com/s/articleView?id=sf.flow_build_data_integrate.htm&language=en_US&type=5) ·
[Package actions](https://developer.salesforce.com/docs/platform/api-action/guide/actions-obj-apex.html)

## Bitrix24

The vendor documents the following families in the node editor and its
linked group guides. Availability can vary by plan and rollout. A Smart
Process can define its own records, stages, funnels, rules, and triggers.
The former storefront mode with separate orders remains relevant to
existing deployments. The current storefront guide describes creating a
CRM deal for a storefront purchase.
[Node editor overview](https://helpdesk.bitrix24.ru/open/27455366/) ·
[Smart Processes](https://helpdesk.bitrix24.ru/open/18913884/) ·
[Storefront to CRM](https://helpdesk.bitrix24.ru/open/28841930/) ·
[Store order modes](https://helpdesk.bitrix24.ru/open/13632830/)

| Group | Typical work |
| --- | --- |
| Sales and CRM | Respond to record changes or a manual start, create and modify CRM records, route ownership, and create work for linked records. [CRM triggers](https://helpdesk.bitrix24.ru/open/29180890/) · [CRM actions](https://helpdesk.bitrix24.ru/open/28872192/) |
| Marketing and lead generation | Respond to a filled form or website return, create or update leads, and create a QR link. [Marketing and lead nodes](https://helpdesk.bitrix24.ru/open/28323372/) |
| Customer and internal communications | Contact customers and notify staff, publish internal updates, or create a conversation for a process. [Customer communications](https://helpdesk.bitrix24.ru/open/29017388/) · [Internal communications](https://helpdesk.bitrix24.ru/open/28771466/) |
| Customer documents and HR e-signature | Route customer documents and start actions around employee document approval or signing. [Customer documents](https://helpdesk.bitrix24.ru/open/28771406/) · [HR documents](https://helpdesk.bitrix24.ru/open/28771498/) |
| HR and team management | Employee and team processes such as leave, staffing, or reporting. [HR and teams](https://helpdesk.bitrix24.ru/open/28812992/) |
| Tasks and assignment | Create and assign work with parameters carried from the process. [Task groups](https://helpdesk.bitrix24.ru/open/29046698/) |
| Feedback and appointments | Capture feedback, follow booking changes, and handle reminders, appointment confirmation or missed visits. [Feedback](https://helpdesk.bitrix24.ru/open/28872202/) · [Appointments](https://helpdesk.bitrix24.ru/open/28868054/) |
| Payment and operations | React to payment-related events, route work in digital workplaces, and use general operations. [Payments](https://helpdesk.bitrix24.ru/open/29181692/) · [Digital workplaces](https://helpdesk.bitrix24.ru/open/29027696/) · [Other operations](https://helpdesk.bitrix24.ru/open/28751802/) |
| Process control and AI | Pause and resume by time or condition, start other processes, analyze text and route results. The main guide shows parallel legal and manager review, purchase-request routing, CRM follow-up and AI intake classification. [Process control](https://helpdesk.bitrix24.ru/open/28672232/) · [AI nodes](https://helpdesk.bitrix24.ru/open/28663784/) · [Editor examples](https://helpdesk.bitrix24.ru/open/27455366/) |

## HubSpot Workflows and pipeline rules

The full object scope on the referenced workflow page, grouped below.
Some objects or advanced actions require a specific Hub, edition, or beta.
[Supported workflow objects and use cases](https://knowledge.hubspot.com/workflows/understand-workflow-object-types)

- **CRM and work.** Contacts, companies, leads, deals, projects, tasks,
  goals, and users.
- **Customer interactions.** Calls, conversations, one-to-one emails,
  meetings, tickets, and feedback submissions.
- **Marketing and content.** Campaigns, marketing events, social posts,
  and media.
- **Commerce.** Quotes, orders, invoices, payments, credit memos,
  subscriptions, and contracts.
- **Extensibility.** Custom objects.

Its published examples include form-to-deal, content-triggered nurture,
enrichment and account intent, stage-driven assignments, campaign budget
alerts, follow-ups on unviewed quotes, alerts when quotes are signed,
appointment-to-deal, content publication announcements, and ticket rerouting
during absence or outside working hours. Pipeline rules separately constrain
record stage transitions. Depending on object and plan, configure stage
skipping or reversal, stage edit access, deal approval, or requiring a deal
on lead qualification. [Pipeline rules](https://knowledge.hubspot.com/object-settings/set-up-pipeline-rules)

## Shopify Flow

All 84 built-in triggers listed in the public index, grouped by business
scenario. App-provided triggers and the template library add further coverage.
A trigger reacts to an event. Checkout policy or validation is a separate
product surface.
[Complete trigger index](https://help.shopify.com/en/manual/shopify-flow/reference/triggers) ·
[Action index](https://help.shopify.com/en/manual/shopify-flow/reference/actions) ·
[Checkout validation](https://shopify.dev/docs/apps/build/checkout/cart-checkout-validation)

| Event family | Supported trigger cases |
| --- | --- |
| Discounts and assortments | Creation of an automatic discount or discount code. Creation and deletion of a collection. |
| Companies and accounts | Creating a company, company location or company contact. Assigning a permission to a company contact. Enabling or disabling a customer account. Creation and deletion of a customer. |
| Buyer engagement | Joining a segment, abandoning checkout, leaving without purchasing, opting into email marketing, adding customer tags and removing them. |
| Customer payment methods | Creation, modification, and revocation of a saved method. |
| Order and payment | Creation and deletion of a draft order. Order creation, cancellation, deletion, fulfillment and payment. Risk assessment, order transaction creation, tender transaction creation, and a payment due date. |
| Fulfillment | Fulfillment creation and a fulfillment event. Fulfillment order readiness, cancellation, reschedule, move, split and merge. Applying or releasing holds. Preparing lines for local delivery or collection. Submitting, accepting or rejecting a fulfillment request or its cancellation request. Failure to fulfill. |
| Catalog, inventory, and content | Product creation, change, deletion and status change. Variant addition or removal, quantity changes, depletion and restock. Inventory item creation or deletion. Transfer ready for dispatch or completed. Creation of a metaobject record. |
| Returns, refunds and disputes | Opening a dispute and creating a refund. A return is requested, approved, declined, cancelled, processed, closed or reopened. |
| Selling plans and subscriptions | Add, update or delete a selling-plan group. Create or update a subscription contract. Billing attempt succeeds, fails or requires a challenge. |
| Platform | Scheduled run and workflow error. |

Relevant no-code actions include updating tags or metadata, holding
fulfillment, changing a record, notifying people, and calling external HTTP
services in eligible plans. Shopify B2B can submit orders as drafts for
manual review at company-location scope.
[HTTP action](https://help.shopify.com/en/manual/shopify-flow/reference/actions/send-http-request) ·
[B2B draft review](https://help.shopify.com/en/manual/b2b/checkout-and-orders/checkout-settings)

## Odoo Studio and Approvals

Studio rules apply to selected models and include model-specific change
triggers, mail events, before/after timing rules, creation, update, deletion,
UI changes, and inbound webhooks. Conditional button approval can require
multiple users or groups in order and enforce distinct approvers. The
documented Studio examples include CRM stage automation, follow-up after a
sale, task priority and assignment, contact data changes, and integration
via webhooks. [Studio automation rules](https://www.odoo.com/documentation/19.0/applications/studio/automated_actions.html) ·
[Approval rules](https://www.odoo.com/documentation/19.0/applications/studio/approval_rules.html)

The separate Approvals app supports configurable request types and approvers.
Expenses and purchasing also have their own workflows in the relevant
applications. A button, an automatic rule, and a domain document state are
different product surfaces to account for when comparing capabilities.
[Approvals app](https://www.odoo.com/app/approvals-features) ·
[Expense approval](https://www.odoo.com/documentation/19.0/applications/finance/expenses/approve_expenses.html) ·
[Purchase quotations](https://www.odoo.com/documentation/19.0/applications/inventory_and_mrp/purchase/manage_deals/rfq.html)

## ERPNext and Frappe

A workflow can define states, roles, conditions and transitions on a chosen
DocType, including rules for how a document is submitted. Documented cases
include multi-level quote approval, approval of purchase or sales orders and
leave applications, and approval of data records such as an item, item price
or pricing rule. The platform distinguishes work performed during a
transition from work dispatched after it. Custom or app-defined transition
actions have their own implementation and deployment requirements.
[Workflow setup](https://docs.frappe.io/erpnext/workflows) ·
[Workflow states and examples](https://docs.frappe.io/erpnext/workflow-state) ·
[Master data approval](https://docs.frappe.io/erpnext/setting-workflows-on-masters) ·
[Transition tasks](https://docs.frappe.io/erpnext/workflow-transition-tasks)

## n8n

The template library is a reference for integration workflows and for how
users discover reusable scenarios. Its current menu groups examples around
AI, sales, IT operations, marketing, document operations, and support.
Subcategories include use cases such as lead handling, tool-driven agents,
document extraction, and support chatbots. The library is open-ended and
includes community contributions. The public list is the full searchable
source for individual recipes.
[n8n workflow template catalog](https://n8n.io/workflows/)

## Requirements to bring back to the RusToK matrix

| Product question | Evidence to require from a RusToK case |
| --- | --- |
| How many related lifecycles need independent states? | Model corporate quote request, supplier proposal and approval separately when their owners differ. Model the buyer order, seller allocation or portion, individual line, payment, and return with their own authorities. Explain what starts a child process and how confirmed results advance the parent. |
| What changes before a business operation can proceed? | Prove that rules such as purchasing approval, quote or item approval, and a return decision are enforced on every supported owner entry point. An event-driven notification has different admission and failure semantics. |
| Can the same editor serve work outside commerce? | Exercise one service case with intake, assignment, SLA, escalation and resolution. Use a second case such as knowledge article review or CRM onboarding to test reusable forms, queries, and actions. |
| Can operators see and act on exceptions? | Show the exact subject and pending decision, who may act, and which revision is waiting. Test rework, substitute approval, partial outcomes and a timeout racing a human action. |
| Can the same feature support both default diagrams and extensions? | Compare a browsable set of supplied processes by module with the catalog of independently published action blocks. Prove editing and restoring an active definition, and prove a contributed owner action can be selected and used from a different module. |
| Which automation roles should be distinct in the user interface? | Expose the choice between a rule at a business decision point, a long-running case, or a post-event integration from the same editor. Each choice has a documented trigger, authority, publication and recovery path. |
