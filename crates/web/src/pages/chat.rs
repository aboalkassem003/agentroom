use std::time::Duration;

use agentroom_shared::{AgentDto, AuthorKind, GroupDto, GroupMode, MessageDto, UpdateGroupRequest};
use leptos::{ev::SubmitEvent, html::Div, prelude::*, task::spawn_local};
use leptos_router::hooks::use_params_map;

use crate::{
    api,
    pages::ErrorBanner,
    util::{enum_str, local_time, parse_enum, random_key},
};

/// How often the chat checks for new messages. Replaced by server push (SSE) in Phase 4.
const POLL_EVERY: Duration = Duration::from_secs(3);

#[component]
pub fn ChatPage() -> impl IntoView {
    let params = use_params_map();
    let group_id = move || params.read().get("id").unwrap_or_default();

    let group = RwSignal::new(None::<GroupDto>);
    let messages = RwSignal::new(Vec::<MessageDto>::new());
    let agents = RwSignal::new(Vec::<AgentDto>::new());
    let error = RwSignal::new(None::<String>);
    let draft = RwSignal::new(String::new());
    let sending = RwSignal::new(false);
    let show_panel = RwSignal::new(false);
    let list_ref = NodeRef::<Div>::new();

    // Appends messages we have not seen yet, keeping seq order.
    let merge = move |incoming: Vec<MessageDto>| {
        messages.update(|list| {
            for m in incoming {
                if !list.iter().any(|x| x.id == m.id) {
                    list.push(m);
                }
            }
            list.sort_by_key(|m| m.seq);
        });
    };

    let refresh = move || {
        let id = group_id();
        if id.is_empty() {
            return;
        }
        let after = messages.with_untracked(|l| l.last().map(|m| m.seq).unwrap_or(0));
        spawn_local(async move {
            match api::get_group(&id).await {
                Ok(g) => group.set(Some(g)),
                Err(e) => error.set(Some(e.message)),
            }
            if let Ok(new) = api::list_messages(&id, after).await {
                merge(new);
            }
        });
    };

    spawn_local(async move {
        if let Ok(list) = api::list_agents().await {
            agents.set(list);
        }
    });
    refresh();

    if let Ok(handle) = set_interval_with_handle(refresh, POLL_EVERY) {
        on_cleanup(move || handle.clear());
    }

    // Keep the newest message in view.
    Effect::new(move |_| {
        messages.track();
        if let Some(el) = list_ref.get() {
            el.set_scroll_top(el.scroll_height());
        }
    });

    let agent_name = move |id: &str| {
        agents.with(|list| {
            list.iter()
                .find(|a| a.id == id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "agent".into())
        })
    };

    let send = move || {
        let content = draft.get_untracked().trim().to_string();
        if content.is_empty() || sending.get_untracked() {
            return;
        }
        let id = group_id();
        let key = random_key();
        sending.set(true);
        spawn_local(async move {
            match api::post_message(&id, content, key).await {
                Ok(m) => {
                    draft.set(String::new());
                    merge(vec![m]);
                }
                Err(e) => error.set(Some(e.message)),
            }
            sending.set(false);
        });
    };

    let toggle_pause = move |_| {
        let Some(g) = group.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match api::set_paused(&g.id, !g.paused).await {
                Ok(g) => group.set(Some(g)),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    view! {
        <section class="chat">
            <div class="chat-head">
                <div class="chat-title">
                    <h1>{move || group.get().map(|g| g.name).unwrap_or_default()}</h1>
                    {move || group.get().map(|g| view! {
                        <span class="meta">
                            {match g.mode { GroupMode::MentionOnly => "mention only", GroupMode::LeadReview => "lead review" }}
                            {format!(" · turns {}/{}", g.agent_turns_since_human, g.max_agent_turns)}
                        </span>
                    })}
                </div>
                <div class="row">
                    <button on:click=toggle_pause class:warn=move || group.get().is_some_and(|g| g.paused)>
                        {move || if group.get().is_some_and(|g| g.paused) { "Resume" } else { "Pause" }}
                    </button>
                    <button on:click=move |_| show_panel.update(|s| *s = !*s)>"Agents"</button>
                </div>
            </div>
            <ErrorBanner error/>

            <Show when=move || show_panel.get()>
                <GroupPanel group agents error/>
            </Show>

            <div class="messages" node_ref=list_ref>
                <Show when=move || messages.with(Vec::is_empty)>
                    <p class="empty">"No messages yet. Mention an agent with @name to give it work."</p>
                </Show>
                <For each=move || messages.get() key=|m| m.id.clone() children=move |m| {
                    let mine = m.author_kind == AuthorKind::User;
                    let author = if mine { "You".to_string() } else { agent_name(&m.author_id) };
                    view! {
                        <div class="bubble" class:mine=mine>
                            <div class="bubble-head">
                                <strong>{author}</strong>
                                <span class="meta">{format!("#{} · {}", m.seq, local_time(&m.created_at))}</span>
                            </div>
                            <div class="bubble-body">{m.content.clone()}</div>
                        </div>
                    }
                }/>
            </div>

            <form class="composer" on:submit=move |ev: SubmitEvent| { ev.prevent_default(); send(); }>
                <textarea
                    rows="2"
                    placeholder="Write a task… use @name to call an agent"
                    maxlength="8000"
                    bind:value=draft
                    on:keydown=move |ev| {
                        // Enter sends, Shift+Enter adds a line (desktop). Phones use the button.
                        if ev.key() == "Enter" && !ev.shift_key() {
                            ev.prevent_default();
                            send();
                        }
                    }
                ></textarea>
                <button class="primary" type="submit" disabled=sending>"Send"</button>
            </form>
        </section>
    }
}

/// Members, mode, lead and turn limit for one group.
#[component]
fn GroupPanel(
    group: RwSignal<Option<GroupDto>>,
    agents: RwSignal<Vec<AgentDto>>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let to_add = RwSignal::new(String::new());
    let mode = RwSignal::new(String::new());
    let lead = RwSignal::new(String::new());
    let max_turns = RwSignal::new(String::new());

    // Fill the form from the group whenever it loads.
    Effect::new(move |_| {
        if let Some(g) = group.get() {
            mode.set(enum_str(g.mode));
            lead.set(g.lead_agent_id.clone().unwrap_or_default());
            max_turns.set(g.max_agent_turns.to_string());
        }
    });

    let members = move || {
        let ids = group.get().map(|g| g.members).unwrap_or_default();
        agents
            .get()
            .into_iter()
            .filter(|a| ids.contains(&a.id))
            .collect::<Vec<_>>()
    };
    let others = move || {
        let ids = group.get().map(|g| g.members).unwrap_or_default();
        agents
            .get()
            .into_iter()
            .filter(|a| !ids.contains(&a.id))
            .collect::<Vec<_>>()
    };

    let add = move |_| {
        let agent_id = to_add.get_untracked();
        let Some(g) = group.get_untracked() else {
            return;
        };
        if agent_id.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::add_member(&g.id, agent_id).await {
                Ok(g) => {
                    group.set(Some(g));
                    to_add.set(String::new());
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    let remove = move |agent_id: String| {
        let Some(g) = group.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match api::remove_member(&g.id, &agent_id).await {
                Ok(()) => {
                    if let Ok(g) = api::get_group(&g.id).await {
                        group.set(Some(g));
                    }
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    let save = move |_| {
        let Some(g) = group.get_untracked() else {
            return;
        };
        let lead_id = lead.get_untracked();
        let req = UpdateGroupRequest {
            name: None,
            mode: parse_enum(&mode.get_untracked()),
            lead_agent_id: (!lead_id.is_empty()).then_some(lead_id),
            max_agent_turns: max_turns.get_untracked().parse().ok(),
        };
        spawn_local(async move {
            match api::update_group(&g.id, req).await {
                Ok(g) => group.set(Some(g)),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    view! {
        <div class="panel">
            <h2>"Agents in this group"</h2>
            <ul class="list compact">
                <For each=members key=|a| a.id.clone() children=move |a| {
                    let id = a.id.clone();
                    view! {
                        <li class="list-item">
                            <span class="title">{format!("@{}", a.name)}</span>
                            <span class="meta">{format!("{} · {}", enum_str(a.role), a.model)}</span>
                            <button class="link danger" on:click=move |_| remove(id.clone())>"Remove"</button>
                        </li>
                    }
                }/>
            </ul>
            <div class="row">
                <select bind:value=to_add>
                    <option value="">"Add an agent…"</option>
                    <For each=others key=|a| a.id.clone() children=move |a| view! {
                        <option value=a.id.clone()>{format!("@{}", a.name)}</option>
                    }/>
                </select>
                <button on:click=add>"Add"</button>
            </div>

            <h2>"Rules"</h2>
            <div class="grid">
                <label>"Mode"
                    <select bind:value=mode>
                        <option value="mention_only">"Mention only"</option>
                        <option value="lead_review">"Lead review"</option>
                    </select>
                </label>
                <label>"Lead"
                    <select bind:value=lead>
                        <option value="">"None"</option>
                        <For each=members key=|a| a.id.clone() children=move |a| view! {
                            <option value=a.id.clone()>{format!("@{}", a.name)}</option>
                        }/>
                    </select>
                </label>
                <label>"Max agent turns"
                    <input type="number" min="1" max="20" bind:value=max_turns/>
                </label>
            </div>
            <button class="primary" on:click=save>"Save rules"</button>
        </div>
    }
}
