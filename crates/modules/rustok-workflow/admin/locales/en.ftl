workflow-badge = Workflow
workflow-error-loadWorkflows = Could not load processes
workflow-openOverview = Overview
workflow-section-subtitle = Select a process to inspect its journal.
workflow-section-title = Processes
workflow-status-active = Active
workflow-status-archived = Archived
workflow-status-draft = Draft
workflow-status-paused = Paused
workflow-table-clear = Clear
workflow-table-details = View details ->
workflow-table-failures = Failures
workflow-table-name = Name
workflow-table-selected =
    { $count ->
        [one] { $count } workflow selected
       *[other] { $count } workflows selected
    }
workflow-table-status = Status
workflow-table-updated = Updated
workflow-search-placeholder = Search by name...
# plural-exempt: label form 'Total workflows: N' needs no agreement
workflow-total = Total workflows: { $count }
workflow-title = Workflow
workflow-empty = No processes yet
workflow-subtitle = Inspect process definitions, execution history and pending waits.
workflow-runs = Executions
workflow-versions = Versions
workflow-missing = Process not found
workflow-status-unknown = Unknown
workflow-signal = Send signal
workflow-cancel = Cancel execution
workflow-confirm = Confirm cancellation
workflow-inspect = Inspect wait
workflow-review = Review interruption
workflow-noReview = No continuation review available
workflow-evidence = Evidence without secrets (32–2048 bytes)
workflow-attest = I stopped the previous worker and verified all effects
workflow-closeRun = Close as failed
