use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_grid_leptos::{DataGrid, GridColumnDef};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{
    Alert, AlertVariant, Badge, BadgeVariant, Card, CardContent, CardDescription, CardHeader,
    CardTitle,
};

use crate::core::{
    ChannelListItemViewModel, E2eeDeviceAuditViewModel, MessengerAdminLabels, MessengerAdminTab,
};
use crate::transport;

/// Builds a resource the response resolves.
///
/// The module admin mounts inside the layout route that declares `SsrMode::Async`, so a
/// `LocalResource` here is `pending()` on the server and the reader is served the `Suspense`
/// fallback. See `DECISIONS/2026-11-13-standalone-admin-editor-delivery.md`.
fn loaded_resource<S, Fut, T>(
    source: impl Fn() -> S + Send + Sync + 'static,
    fetcher: impl Fn(S) -> Fut + Send + Sync + 'static,
) -> Resource<T>
where
    S: PartialEq + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: serde::Serialize + for<'de> serde::Deserialize<'de> + Send + Sync + 'static,
{
    Resource::new(source, fetcher)
}

#[component]
pub fn MessengerAdmin() -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let labels = StoredValue::new(MessengerAdminLabels::resolve(
        route_context.locale.as_deref(),
    ));

    let (active_tab, set_active_tab) = signal(MessengerAdminTab::Overview);

    let overview_resource = loaded_resource(
        move || (token.get(), tenant.get()),
        move |(tok, ten)| async move { transport::fetch_overview(tok, ten).await },
    );

    let channels_resource = loaded_resource(
        move || (token.get(), tenant.get()),
        move |(tok, ten)| async move { transport::fetch_channels(tok, ten).await },
    );

    let devices_resource = loaded_resource(
        move || (token.get(), tenant.get()),
        move |(tok, ten)| async move { transport::fetch_e2ee_devices(tok, ten).await },
    );

    let l = labels.get_value();

    view! {
        <div class="space-y-6">
            // Page Header
            <div class="flex flex-col gap-1 sm:flex-row sm:items-center sm:justify-between">
                <div>
                    <span class="text-xs font-semibold tracking-wider text-primary uppercase">
                        {l.eyebrow.clone()}
                    </span>
                    <h1 class="text-2xl font-bold tracking-tight text-foreground sm:text-3xl">
                        {l.title.clone()}
                    </h1>
                    <p class="text-sm text-muted-foreground">
                        {l.subtitle.clone()}
                    </p>
                </div>
            </div>

            // Navigation Tabs
            <div class="flex border-b border-border space-x-1">
                <button
                    type="button"
                    class=move || {
                        if active_tab.get() == MessengerAdminTab::Overview {
                            "border-b-2 border-primary px-4 py-2 text-sm font-semibold text-primary transition-colors"
                        } else {
                            "border-b-2 border-transparent px-4 py-2 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                        }
                    }
                    on:click=move |_| set_active_tab.set(MessengerAdminTab::Overview)
                >
                    {labels.get_value().tab_overview}
                </button>
                <button
                    type="button"
                    class=move || {
                        if active_tab.get() == MessengerAdminTab::Channels {
                            "border-b-2 border-primary px-4 py-2 text-sm font-semibold text-primary transition-colors"
                        } else {
                            "border-b-2 border-transparent px-4 py-2 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                        }
                    }
                    on:click=move |_| set_active_tab.set(MessengerAdminTab::Channels)
                >
                    {labels.get_value().tab_channels}
                </button>
                <button
                    type="button"
                    class=move || {
                        if active_tab.get() == MessengerAdminTab::E2ee {
                            "border-b-2 border-primary px-4 py-2 text-sm font-semibold text-primary transition-colors"
                        } else {
                            "border-b-2 border-transparent px-4 py-2 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                        }
                    }
                    on:click=move |_| set_active_tab.set(MessengerAdminTab::E2ee)
                >
                    {labels.get_value().tab_e2ee}
                </button>
                <button
                    type="button"
                    class=move || {
                        if active_tab.get() == MessengerAdminTab::Federation {
                            "border-b-2 border-primary px-4 py-2 text-sm font-semibold text-primary transition-colors"
                        } else {
                            "border-b-2 border-transparent px-4 py-2 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                        }
                    }
                    on:click=move |_| set_active_tab.set(MessengerAdminTab::Federation)
                >
                    {labels.get_value().tab_federation}
                </button>
            </div>

            // Active Tab Content
            {
                move || {
                    let lbl = labels.get_value();
                    match active_tab.get() {
                        MessengerAdminTab::Overview => {
                            view! {
                                <div class="space-y-6">
                                    // Key Metrics Grid
                                    <div class="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
                                        <Card>
                                            <CardHeader>
                                                <CardTitle>{lbl.stat_conversations.clone()}</CardTitle>
                                            </CardHeader>
                                            <CardContent>
                                                <span class="text-3xl font-bold">
                                                    {move || overview_resource.get().and_then(|r| r.ok()).map(|o| o.active_conversations_count).unwrap_or(0)}
                                                </span>
                                            </CardContent>
                                        </Card>

                                        <Card>
                                            <CardHeader>
                                                <CardTitle>{lbl.stat_streaming.clone()}</CardTitle>
                                            </CardHeader>
                                            <CardContent>
                                                <span class="text-3xl font-bold text-primary">
                                                    {move || overview_resource.get().and_then(|r| r.ok()).map(|o| o.partitions_count).unwrap_or(16)}
                                                </span>
                                            </CardContent>
                                        </Card>

                                        <Card>
                                            <CardHeader>
                                                <CardTitle>{lbl.stat_e2ee_devices.clone()}</CardTitle>
                                            </CardHeader>
                                            <CardContent>
                                                <span class="text-3xl font-bold">
                                                    {move || overview_resource.get().and_then(|r| r.ok()).map(|o| o.registered_devices_count).unwrap_or(0)}
                                                </span>
                                            </CardContent>
                                        </Card>

                                        <Card>
                                            <CardHeader>
                                                <CardTitle>{lbl.stat_matrix.clone()}</CardTitle>
                                            </CardHeader>
                                            <CardContent>
                                                <Badge variant=BadgeVariant::Outline>
                                                    {lbl.federation_status.clone()}
                                                </Badge>
                                            </CardContent>
                                        </Card>
                                    </div>

                                    // Streaming Details Card
                                    <Card>
                                        <CardHeader>
                                            <CardTitle>{lbl.streaming_title.clone()}</CardTitle>
                                            <CardDescription>
                                                "Sub-millisecond horizontal message bus partitioned by tenant and conversation"
                                            </CardDescription>
                                        </CardHeader>
                                        <CardContent>
                                            <div class="grid grid-cols-1 md:grid-cols-3 gap-4 text-sm">
                                                <div class="rounded-lg border border-border p-3 bg-muted/40">
                                                    <div class="text-xs text-muted-foreground">{lbl.streaming_topic.clone()}</div>
                                                    <div class="font-mono font-medium mt-1">"rustok-messenger-events"</div>
                                                </div>
                                                <div class="rounded-lg border border-border p-3 bg-muted/40">
                                                    <div class="text-xs text-muted-foreground">{lbl.streaming_group.clone()}</div>
                                                    <div class="font-mono font-medium mt-1">"rustok-messenger-workers"</div>
                                                </div>
                                                <div class="rounded-lg border border-border p-3 bg-muted/40">
                                                    <div class="text-xs text-muted-foreground">{lbl.streaming_partitions.clone()}</div>
                                                    <div class="font-mono font-medium mt-1">"16 Partitions (Monotonic Hashing)"</div>
                                                </div>
                                            </div>
                                        </CardContent>
                                    </Card>
                                </div>
                            }.into_any()
                        }
                        MessengerAdminTab::Channels => {
                            view! {
                                <Card>
                                    <CardHeader>
                                        <div class="flex items-center justify-between">
                                            <div>
                                                <CardTitle>{lbl.channels_title.clone()}</CardTitle>
                                                <CardDescription>"Manage multi-lingual channels and topic hierarchies"</CardDescription>
                                            </div>
                                        </div>
                                    </CardHeader>
                                    <CardContent>
                                        {
                                            move || match channels_resource.get() {
                                                Some(Ok(channels)) => view! { <ChannelsGrid
                                                    rows=channels.iter().map(ChannelListItemViewModel::from_payload).collect()
                                                    labels=labels.get_value()
                                                /> }.into_any(),
                                                Some(Err(_)) => view! {
                                                    <Alert variant=AlertVariant::Destructive>
                                                        {labels.get_value().channels_error}
                                                    </Alert>
                                                }.into_any(),
                                                None => view! { <ChannelsGrid rows=Vec::new() labels=labels.get_value() loading=true /> }.into_any(),
                                            }
                                        }
                                    </CardContent>
                                </Card>
                            }.into_any()
                        }
                        MessengerAdminTab::E2ee => {
                            view! {
                                <div class="space-y-6">
                                    <Alert variant=AlertVariant::Info>
                                        <div class="flex flex-col gap-1">
                                            <span class="font-semibold">{lbl.e2ee_badge.clone()}</span>
                                            <span class="text-xs">
                                                {lbl.e2ee_description.clone()}
                                            </span>
                                        </div>
                                    </Alert>

                                    <Card>
                                        <CardHeader>
                                            <CardTitle>{lbl.e2ee_title.clone()}</CardTitle>
                                            <CardDescription>"Public identity keys and one-time prekeys (OTK) pool inspection"</CardDescription>
                                        </CardHeader>
                                        <CardContent>
                                            {
                                                move || match devices_resource.get() {
                                                    Some(Ok(devices)) => view! { <DevicesGrid
                                                        rows=devices.into_iter().map(|device| {
                                                            let id = (device.user_id, device.device_id.clone());
                                                            (id, E2eeDeviceAuditViewModel::from_payload(&device))
                                                        }).collect()
                                                        labels=labels.get_value()
                                                    /> }.into_any(),
                                                    Some(Err(_)) => view! {
                                                        <Alert variant=AlertVariant::Destructive>
                                                            {labels.get_value().e2ee_error}
                                                        </Alert>
                                                    }.into_any(),
                                                    None => view! { <DevicesGrid rows=Vec::new() labels=labels.get_value() loading=true /> }.into_any(),
                                                }
                                            }
                                        </CardContent>
                                    </Card>
                                </div>
                            }.into_any()
                        }
                        MessengerAdminTab::Federation => {
                            view! {
                                <Card>
                                    <CardHeader>
                                        <CardTitle>{lbl.federation_title.clone()}</CardTitle>
                                        <CardDescription>
                                            "Bridges native RusToK conversations with external Matrix/Element homeservers"
                                        </CardDescription>
                                    </CardHeader>
                                    <CardContent>
                                        <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
                                            <div class="rounded-lg border border-border p-4 bg-muted/30">
                                                <div class="text-xs text-muted-foreground">{lbl.federation_server.clone()}</div>
                                                <div class="font-mono font-medium text-base mt-1">"rustok.org"</div>
                                            </div>
                                            <div class="rounded-lg border border-border p-4 bg-muted/30">
                                                <div class="text-xs text-muted-foreground">{lbl.federation_rooms.clone()}</div>
                                                <div class="font-mono font-medium text-base mt-1">"0 Active Bridges"</div>
                                            </div>
                                        </div>
                                    </CardContent>
                                </Card>
                            }.into_any()
                        }
                    }
                }
            }
        </div>
    }
}

#[component]
fn ChannelsGrid(
    rows: Vec<ChannelListItemViewModel>,
    labels: MessengerAdminLabels,
    #[prop(default = false)] loading: bool,
) -> impl IntoView {
    let columns = [
        ("id", labels.channels_id),
        ("type", labels.channels_type),
        ("title", labels.channels_title_col),
        ("topic", labels.channels_topic_col),
        ("created", labels.channels_created),
    ]
    .into_iter()
    .map(|(id, title)| GridColumnDef::new(id, title).not_sortable())
    .collect();
    let cell_renderer =
        Callback::new(
            |(row, column): (ChannelListItemViewModel, String)| match column.as_str() {
                "id" => {
                    view! { <span class="font-mono text-xs">{row.id_display}</span> }.into_any()
                }
                "type" => view! { <Badge variant=BadgeVariant::Outline>{row.type_label}</Badge> }
                    .into_any(),
                "title" => row.title_display.into_any(),
                "topic" => row.topic_display.into_any(),
                "created" => row.created_at_display.into_any(),
                _ => ().into_any(),
            },
        );
    view! {
        <DataGrid
            columns=columns
            data=RwSignal::new(rows).into()
            key_fn=|row: &ChannelListItemViewModel| row.raw_id
            cell_renderer=cell_renderer
            aria_label=labels.channels_title
            empty_message=labels.channels_empty
            is_loading=Signal::derive(move || loading)
        />
    }
}

type DeviceAuditRow = ((uuid::Uuid, String), E2eeDeviceAuditViewModel);

#[component]
fn DevicesGrid(
    rows: Vec<DeviceAuditRow>,
    labels: MessengerAdminLabels,
    #[prop(default = false)] loading: bool,
) -> impl IntoView {
    let columns = [
        ("device", labels.e2ee_device_id),
        ("user", labels.e2ee_user_id),
        ("identity", labels.e2ee_identity_keys),
        ("prekeys", labels.e2ee_otk_pool),
    ]
    .into_iter()
    .map(|(id, title)| GridColumnDef::new(id, title).not_sortable())
    .collect();
    let cell_renderer = Callback::new(|((_, row), column): (DeviceAuditRow, String)| match column
        .as_str()
    {
        "device" => view! { <span class="font-mono text-xs">{row.device_id}</span> }.into_any(),
        "user" => view! { <span class="font-mono text-xs">{row.user_id_display}</span> }.into_any(),
        "identity" => {
            view! { <Badge variant=BadgeVariant::Outline>{row.has_keys_badge}</Badge> }.into_any()
        }
        "prekeys" => view! {
            <span class="mr-1 font-bold">{row.otk_count}</span>
            <Badge variant=BadgeVariant::Secondary>{row.otk_status}</Badge>
        }
        .into_any(),
        _ => ().into_any(),
    });
    view! {
        <DataGrid
            columns=columns
            data=RwSignal::new(rows).into()
            key_fn=|(id, _): &DeviceAuditRow| format!("{}:{}", id.0, id.1)
            cell_renderer=cell_renderer
            aria_label=labels.e2ee_title
            empty_message=labels.e2ee_empty
            is_loading=Signal::derive(move || loading)
        />
    }
}
