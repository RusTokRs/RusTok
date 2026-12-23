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
        leptos::task::spawn_local(async move {
            let result = transport::submit(scope.clone(), op).await;
            pending.try_set(false);
            if token.try_get_untracked() != Some(scope.0)
                || tenant.try_get_untracked() != Some(scope.1)
                || selected.try_get_untracked() != Some(current.0)
                || mode.try_get_untracked() != Some(current.1)
            {
                return;
            }
            match result {
                Ok(Some(id)) => navigate(&core::edit_href(&id), Default::default()),
                Ok(None) => screen.refetch(),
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
    let (trigger, set_trigger) = signal(
        scenario
            .as_ref()
            .map(|s| s.trigger_config.to_string())
            .unwrap_or_else(|| r#"{"type":"manual"}"#.to_string()),
    );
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
    let webhook =
        Signal::derive(move || core::object(&trigger.get()).is_ok_and(|v| v["type"] == "webhook"));
    view! {
     <section class="space-y-4">
      <label>{label("automation.name","Name")}<Input required=true value=name set_value=set_name render_value=true/></label>
      <label>{label("automation.description","Description")}<Textarea value=description set_value=set_description render_value=true/></label>
      <label>{label("automation.trigger","Trigger (JSON)")}<Textarea value=trigger set_value=set_trigger render_value=true/></label>
      <p class="text-sm text-muted-foreground">{r#"{"type":"event","event_type":"blog.post.published"} · {"type":"cron","expression":"0 0 9 * * *"} · {"type":"webhook"}"#}</p>
      <Show when=move||webhook.get()>
       <label>{label("automation.slug","Webhook slug")}<Input value=slug set_value=set_slug render_value=true/></label>
       <label>{label("automation.secret","Webhook secret")}<Input r#type="password" value=secret set_value=set_secret/></label>
       <p class="text-sm text-muted-foreground">{label("automation.secret_hint","32–128 bytes; leave blank only to keep the existing binding.")}</p>
      </Show>
      <Show when=move||had_webhook && !webhook.get()>
       <p class="text-sm text-muted-foreground">{label("automation.revoke_hint","Saving removes the previous webhook binding.")}</p>
      </Show>
      <Button disabled=busy on_click=Box::new(move||submit.run(core::save(id.clone(),name.get_untracked(),description.get_untracked(),trigger.get_untracked(),slug.get_untracked(),secret.get_untracked(),previous_slug.as_deref())))>{label("automation.save","Save")}</Button>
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
    let (kind, set_kind) = signal("CONDITION".to_owned());
    let (config, set_config) = signal("{}".to_owned());
    let (policy, set_policy) = signal("STOP".to_owned());
    let (payload, set_payload) = signal("{}".to_owned());
    let position = core::step_position(&current);
    let id = StoredValue::new(current.id);
    let active = current.status == "ACTIVE";
    let manual = active && current.trigger_config["type"] == "manual";
    view! {
     <section class="space-y-3">
      <h2 class="font-semibold">{label("automation.steps","Steps")}</h2>
      <ol>{current.steps.into_iter().map(|step|view!{
       <li class="flex items-center gap-3 py-2">{step.position}" · "{step.step_type}" · "{step.on_error}
         <code class="break-all">{step.config.to_string()}</code>
         <Button disabled=busy on_click=Box::new(move||submit.run(Ok(Request::Remove(id.get_value(),step.id.clone()))))>{label("automation.remove","Remove")}</Button>
       </li>
      }).collect_view()}</ol>
      <label>{label("automation.type","Step type")}<Select options=options(core::TYPES) value=kind set_value=set_kind/></label>
      <label>{label("automation.policy","On error")}<Select options=options(&["STOP","SKIP","RETRY"]) value=policy set_value=set_policy/></label>
      <label>{label("automation.config","Step configuration (JSON)")}<Textarea value=config set_value=set_config render_value=true/></label>
      <div class="flex gap-3">
       <Button disabled=busy on_click=Box::new(move||submit.run(core::append(id.get_value(),position,kind.get_untracked(),config.get_untracked(),policy.get_untracked())))>{label("automation.append","Add step")}</Button>
       <Button disabled=busy on_click=Box::new(move||submit.run(Ok(Request::Update(id.get_value(),serde_json::json!({"status":if active{"PAUSED"}else{"ACTIVE"}})))))>{if active{label("automation.pause","Pause")}else{label("automation.activate","Activate")}}</Button>
      </div>
      {manual.then(||view!{
       <label>{label("automation.payload","Run payload (JSON)")}<Textarea value=payload set_value=set_payload render_value=true/></label>
       <Button disabled=busy on_click=Box::new(move||submit.run(core::object(&payload.get_untracked()).map(|v|Request::Run(id.get_value(),v))))>{label("automation.run","Run")}</Button>
      })}
      <h2 class="font-semibold">{label("automation.versions","Versions")}</h2>
      <ul>{versions.into_iter().map(|v|view!{<li class="flex gap-3 items-center">"v"{v.version}" · "{v.created_at}<Button disabled=busy on_click=Box::new(move||submit.run(Ok(Request::Restore(id.get_value(),v.version))))>{label("automation.restore","Restore")}</Button></li>}).collect_view()}</ul>
     </section>
    }
}
