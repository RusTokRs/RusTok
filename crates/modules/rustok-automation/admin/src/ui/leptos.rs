use crate::model::{Request, Scenario, Screen, Version};
use crate::{core, i18n::t, transport};
use leptos::prelude::*;
use leptos_router::components::A;
use leptos_ui_routing::{mounted_href, use_route_query_value};
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, Input, Select, SelectOption, Textarea};

type Submit = Callback<Result<Request, String>>;

fn label(key: &str, fallback: &str) -> String {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    t(locale.as_deref(), key, fallback)
}

#[component]
pub fn AutomationAdmin() -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let route = use_context::<UiRouteContext>().unwrap_or_default();
    let templates = route.subpath_matches("templates");
    let nav = core::automation_admin_nav_view_model(route.route_segment.as_deref(), templates);
    let selected = use_route_query_value("workflow_id");
    let mode = use_route_query_value("mode");
    let screen = Resource::new(
        move || ((token.get(), tenant.get()), selected.get(), mode.get()),
        move |(scope, id, mode)| {
            transport::screen(scope, templates, id, mode.as_deref() == Some("new"))
        },
    );
    let error = RwSignal::new(None::<String>);
    let execution = RwSignal::new(
        None::<(
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        )>,
    );
    let execution_label = label("automation.execution", "Execution");
    let pending = RwSignal::new(false);
    let busy = Signal::derive(move || pending.get());
    let navigate = leptos_router::hooks::use_navigate();
    let submit = Callback::new(move |command: Result<Request, String>| {
        if pending.get_untracked() {
            return;
        }
        let op = match command {
            Ok(op) => op,
            Err(message) => {
                error.set(Some(message));
                return;
            }
        };
        let scope = (token.get_untracked(), tenant.get_untracked());
        let current = (selected.get_untracked(), mode.get_untracked());
        let navigate = navigate.clone();
        pending.set(true);
        error.set(None);
        execution.set(None);
        leptos::task::spawn_local(async move {
            let result = transport::submit(scope.clone(), op).await;
            pending.try_set(false);
            if token.try_get_untracked() != Some(scope.0.clone())
                || tenant.try_get_untracked() != Some(scope.1.clone())
                || selected.try_get_untracked() != Some(current.0.clone())
                || mode.try_get_untracked() != Some(current.1.clone())
            {
                return;
            }
            match result {
                Ok(transport::SubmitResult::Created(id)) => {
                    navigate(&core::edit_href(&id), Default::default())
                }
                Ok(transport::SubmitResult::Execution(id)) => {
                    execution.set(Some((id, scope.0, scope.1, current.0, current.1)));
                    screen.refetch();
                }
                Ok(transport::SubmitResult::Accepted) => screen.refetch(),
                Err(message) => error.set(Some(message)),
            }
        });
    });
    view! {
    <section class="space-y-6">
     <h1 class="text-2xl font-semibold">{label("automation.title","Automation")}</h1>
     <nav class="flex gap-4 text-primary">
       <A href=mounted_href(&nav.module_href)>{label("automation.list","Scenarios")}</A>
       <A href=mounted_href(&format!("{}?mode=new",nav.module_href))>{label("automation.new","New scenario")}</A>
       <A href=mounted_href(&nav.template_href)>{label("automation.templates","Templates")}</A>
     </nav>
     <p role="alert" class="text-destructive">{move||error.get()}</p>
     <p role="status">{move||execution.get().filter(|(_,tok,ten,sel,m)|*tok==token.get() && *ten==tenant.get() && *sel==selected.get() && *m==mode.get()).map(|(id,..)|format!("{execution_label}: {id}"))}</p>
     <Suspense fallback=||view!{<p>"…"</p>}>
      {move||screen.get().map(|result|match result{
       Err(message)=>view!{<p role="alert">{message}</p>}.into_any(),
       Ok(Screen::List(rows))=>view!{
         <ul class="divide-y">{rows.into_iter().map(|row|view!{
          <li class="flex justify-between py-3"><A href=mounted_href(&core::edit_href(&row.id))>{row.name}</A>{row.status}</li>
         }).collect_view()}</ul>
       }.into_any(),
       Ok(Screen::Templates(rows))=>view!{
          <div class="grid gap-4 md:grid-cols-2">{rows.into_iter().map(core::workflow_template_card_view_model).map(|template|view!{
           <Template template submit busy/>
          }).collect_view()}</div>
       }.into_any(),
       Ok(Screen::Editor(scenario,versions))=>view!{<Editor scenario versions submit busy/>}.into_any()
      })}
     </Suspense>
    </section>}
}

#[component]
fn Template(
    template: core::WorkflowTemplateCardViewModel,
    submit: Submit,
    busy: Signal<bool>,
) -> impl IntoView {
    let (name, set_name) = signal(template.name.clone());
    let id = template.id;
    let prefix = label("automation.prefix", "Scenario from");
    view! {<article class="space-y-3 border rounded-lg p-4">
      <span class=template.category_class_name>{template.category}</span>
      <h2 class="font-semibold">{template.name}</h2>
      <p>{template.description}</p>
      <label>{label("automation.name","Name")}<Input value=name set_value=set_name render_value=true/></label>
      <Button disabled=busy on_click=Box::new(move||{
        let command=core::workflow_template_create_command(&id,&name.get_untracked(),&prefix);
        submit.run(Ok(Request::Instantiate{template_id:command.template_id,name:command.workflow_name}))
      })>{label("automation.use","Create draft")}</Button>
    </article>}
}

#[component]
fn Editor(
    scenario: Option<Scenario>,
    versions: Vec<Version>,
    submit: Submit,
    busy: Signal<bool>,
) -> impl IntoView {
    let (name, set_name) = signal(
        scenario
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_default(),
    );
    let (description, set_description) = signal(
        scenario
            .as_ref()
            .and_then(|s| s.description.clone())
            .unwrap_or_default(),
    );
    let initial_trigger = scenario
        .as_ref()
        .map(|s| s.trigger_config.clone())
        .unwrap_or_else(|| serde_json::json!({"type":"manual"}));
    let (trigger, set_trigger) = signal(
        initial_trigger["type"]
            .as_str()
            .unwrap_or("manual")
            .to_owned(),
    );
    let (event, set_event) = signal(
        initial_trigger["event_type"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    );
    let (cron, set_cron) = signal(
        initial_trigger["expression"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    );
    let initial_trigger = StoredValue::new(initial_trigger);
    let trigger_options = vec![
        SelectOption::new("manual", label("automation.manual", "Manual")),
        SelectOption::new("event", label("automation.event", "Domain event")),
        SelectOption::new("cron", label("automation.cron", "Cron schedule")),
        SelectOption::new("webhook", label("automation.webhook", "Webhook")),
    ];
    let (slug, set_slug) = signal(
        scenario
            .as_ref()
            .and_then(|s| s.webhook_slug.clone())
            .unwrap_or_default(),
    );
    let (secret, set_secret) = signal(String::new());
    let id = scenario.as_ref().map(|s| s.id.clone());
    let previous_slug = scenario.as_ref().and_then(|s| s.webhook_slug.clone());
    let had_webhook = previous_slug.is_some();
    let webhook = Signal::derive(move || trigger.get() == "webhook");
    view! {
     <section class="space-y-4">
      <label>{label("automation.name","Name")}<Input required=true value=name set_value=set_name render_value=true/></label>
      <label>{label("automation.description","Description")}<Textarea value=description set_value=set_description render_value=true/></label>
      <label>{label("automation.trigger","Trigger")}<Select options=trigger_options value=trigger set_value=set_trigger disabled=busy/></label>
      <Show when=move||trigger.get()=="event">
        <label>{label("automation.eventType","Event type")}<Input value=event set_value=set_event render_value=true placeholder="blog.post.published"/></label>
      </Show>
      <Show when=move||trigger.get()=="cron">
        <label>{label("automation.cronExpression","Cron expression (6 fields)")}<Input value=cron set_value=set_cron render_value=true placeholder="0 0 9 * * *"/></label>
      </Show>
      <Show when=move||webhook.get()>
       <label>{label("automation.slug","Webhook slug")}<Input value=slug set_value=set_slug render_value=true/></label>
       <label>{label("automation.secret","Webhook secret")}<Input r#type="password" value=secret set_value=set_secret/></label>
       <p class="text-sm text-muted-foreground">{label("automation.secret_hint","32–128 bytes; leave blank only to keep the existing binding.")}</p>
      </Show>
      <Show when=move||had_webhook && !webhook.get()>
       <p class="text-sm text-muted-foreground">{label("automation.revoke_hint","Saving removes the previous webhook binding.")}</p>
      </Show>
      <Button disabled=busy on_click=Box::new(move||submit.run(core::save(id.clone(),name.get_untracked(),description.get_untracked(),core::trigger_config(&initial_trigger.get_value(),&trigger.get_untracked(),&event.get_untracked(),&cron.get_untracked()),slug.get_untracked(),secret.get_untracked(),previous_slug.as_deref())))>{label("automation.save","Save")}</Button>
      {scenario.map(|current|view!{<Steps current versions submit busy/>})}
     </section>
    }
}

fn options(values: &[&str]) -> Vec<SelectOption> {
    values.iter().map(|v| SelectOption::new(*v, *v)).collect()
}

#[component]
fn Steps(
    current: Scenario,
    versions: Vec<Version>,
    submit: Submit,
    busy: Signal<bool>,
) -> impl IntoView {
    let (payload, set_payload) = signal("{}".to_owned());
    let position = core::step_position(&current)
        .map(|n| n.to_string())
        .unwrap_or_default();
    let (kind, set_kind) = signal("CONDITION".to_owned());
    let (config, set_config) = signal(core::step_example("CONDITION"));
    let (policy, set_policy) = signal("STOP".to_owned());
    let (step_position, set_position) = signal(position.clone());
    let (timeout, set_timeout) = signal(String::new());
    let (editing, set_editing) = signal(None::<String>);
    let initial_position = StoredValue::new(position);
    let steps = StoredValue::new(current.steps.clone());
    let id = StoredValue::new(current.id);
    let active = current.status == "ACTIVE";
    let manual = active && current.trigger_config["type"] == "manual";
    let cron = current.trigger_config["type"] == "cron";
    let kinds: Vec<&str> = core::TYPES
        .iter()
        .copied()
        .filter(|kind| !cron || *kind != "WAIT_FOR_SIGNAL")
        .collect();
    let edit_label = label("automation.editStep", "Edit step");
    let append_label = label("automation.append", "Add step");
    let save_label = label("automation.save", "Save");
    let append_button_label = append_label.clone();
    let journal_href = mounted_href(&format!("/modules/workflow?workflow_id={}", id.get_value()));
    view! {
     <section class="space-y-3">
      <h2 class="font-semibold">{label("automation.steps","Steps")}</h2>
      <A href=journal_href>{label("automation.journal","Execution journal")}</A>
      <ol>{current.steps.into_iter().map(|step|{
       let chosen = StoredValue::new(step.clone());
       let delete_id = step.id.clone();
       view!{
        <li class="flex flex-wrap items-center gap-3 py-2">{step.position}" · "{step.step_type}" · "{step.on_error}
          <span>{step.timeout_ms.map(|n|format!("{n} ms")).unwrap_or_else(||"—".into())}</span>
          <Button disabled=busy on_click=Box::new(move||{
             let step = chosen.get_value();
             set_editing.set(Some(step.id));
             set_kind.set(step.step_type);
             set_config.set(serde_json::to_string_pretty(&step.config).unwrap_or_else(|_| "{}".into()));
             set_policy.set(step.on_error);
             set_position.set(step.position.to_string());
             set_timeout.set(step.timeout_ms.map(|n|n.to_string()).unwrap_or_default());
          })>{label("automation.editStep","Edit step")}</Button>
          <Button disabled=busy on_click=Box::new(move||submit.run(Ok(Request::Remove(id.get_value(),delete_id.clone()))))>{label("automation.remove","Remove")}</Button>
        </li>
       }
      }).collect_view()}</ol>
      <div class="space-y-3 rounded border p-4">
       <h3 class="font-semibold">{move||if editing.get().is_some(){edit_label.clone()}else{append_label.clone()}}</h3>
       <label>{label("automation.type","Step type")}<Select disabled=busy options=options(&kinds) value=kind set_value=set_kind on_change=Callback::new(move |kind:String|{
          set_config.set(core::step_example(&kind));
          if kind=="WAIT_FOR_SIGNAL" {set_policy.set("STOP".into());}
       })/></label>
       <label>{label("automation.policy","On error")}<Select disabled=busy options=Signal::derive(move||if kind.get()=="WAIT_FOR_SIGNAL"{options(&["STOP"])}else{options(&["STOP","SKIP","RETRY"])}) value=policy set_value=set_policy/></label>
       <label>{label("automation.position","Position")}<Input disabled=busy r#type="number" value=step_position set_value=set_position render_value=true/></label>
       <p class="text-sm text-muted-foreground">{label("automation.positionHint","Use an unused integer; smaller positions run first.")}</p>
       <label>{label("automation.timeout","Timeout (ms)")}<Input disabled=busy r#type="number" value=timeout set_value=set_timeout render_value=true/></label>
       <p class="text-sm text-muted-foreground">{label("automation.timeoutHint","1–3600000 ms; blank preserves the current/default timeout.")}</p>
       <label>{label("automation.config","Step configuration (JSON)")}<Textarea value=config set_value=set_config render_value=true/></label>
       <Show when=move||policy.get()=="RETRY"><p class="text-sm text-muted-foreground">{label("automation.retryHint","Optional JSON keys: max_retries (0–10), retry_base_ms (0–300000). External requests are not blindly retried.")}</p></Show>
       <div class="flex gap-3">
        <Button disabled=busy on_click=Box::new(move||submit.run(core::save_step(id.get_value(),core::StepDraft{
          id:editing.get_untracked(), position:step_position.get_untracked(),kind:kind.get_untracked(),config:config.get_untracked(),policy:policy.get_untracked(),timeout:timeout.get_untracked(),
        },&steps.get_value(),cron)))>{move||if editing.get().is_some(){save_label.clone()}else{append_button_label.clone()}}</Button>
        <Show when=move||editing.get().is_some()>
         <Button disabled=busy on_click=Box::new(move||{
           set_editing.set(None);set_kind.set("CONDITION".into());set_policy.set("STOP".into());set_config.set(core::step_example("CONDITION"));set_position.set(initial_position.get_value());set_timeout.set(String::new());
         })>{label("automation.back","Cancel")}</Button>
        </Show>
       </div>
      </div>
      <Button disabled=busy on_click=Box::new(move||submit.run(Ok(Request::Update(id.get_value(),serde_json::json!({"status":if active{"PAUSED"}else{"ACTIVE"}})))))>{if active{label("automation.pause","Pause")}else{label("automation.activate","Activate")}}</Button>
      {manual.then(||view!{
       <label>{label("automation.payload","Run payload (JSON)")}<Textarea value=payload set_value=set_payload render_value=true/></label>
       <Button disabled=busy on_click=Box::new(move||submit.run(core::object(&payload.get_untracked()).map(|v|Request::Run(id.get_value(),v))))>{label("automation.run","Run")}</Button>
      })}
      <h2 class="font-semibold">{label("automation.versions","Versions")}</h2>
      <ul>{versions.into_iter().map(|v|view!{<li class="flex gap-3 items-center">"v"{v.version}" · "{v.created_at}<Button disabled=busy on_click=Box::new(move||submit.run(Ok(Request::Restore(id.get_value(),v.version))))>{label("automation.restore","Restore")}</Button></li>}).collect_view()}</ul>
     </section>
    }
}
