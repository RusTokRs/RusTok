# @rustok/automation-admin

## Purpose

Next.js admin package for automation.

## Responsibilities

Create tenant scenarios from scratch or from templates, edit triggers and webhook settings, append or remove ordered steps, restore versions, activate or pause a scenario and run manual scenarios. Code-owned processes are excluded using the summary discriminator and rejected again on detail entry. Workflow owns executable state and the journal.

## Entry points

`AutomationPage and WorkflowFormPage` at `/dashboard/automation`. Use /dashboard/automation/new or /dashboard/automation/<workflowId>. The gallery is on the overview.

## Interactions

The host composes the package through the module registry. Dashboard requests carry the expected session ID and tenant scope to the shared GraphQL gateway. Both Automation and Workflow must be enabled. The template list uses workflowTemplates and creation uses createWorkflowFromTemplate. No private Workflow runtime is linked.

See [CRATE_API.md](CRATE_API.md) for the client contract.
