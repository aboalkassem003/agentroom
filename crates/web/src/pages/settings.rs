use agentroom_shared::{
    AgentDto, AgentRole, ConnectionDto, CreateAgentRequest, CreateConnectionRequest, ProviderKind,
};
use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};

use crate::{
    api,
    pages::ErrorBanner,
    util::{enum_str, parse_enum},
};

#[component]
pub fn SettingsPage() -> impl IntoView {
    let connections = RwSignal::new(Vec::<ConnectionDto>::new());
    let agents = RwSignal::new(Vec::<AgentDto>::new());
    let error = RwSignal::new(None::<String>);

    let reload = move || {
        spawn_local(async move {
            match api::list_connections().await {
                Ok(list) => connections.set(list),
                Err(e) => error.set(Some(e.message)),
            }
            match api::list_agents().await {
                Ok(list) => agents.set(list),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };
    reload();

    view! {
        <section class="page">
            <h1>"Settings"</h1>
            <ErrorBanner error/>
            <Connections connections error reload/>
            <Agents agents connections error reload/>
        </section>
    }
}

#[component]
fn Connections(
    connections: RwSignal<Vec<ConnectionDto>>,
    error: RwSignal<Option<String>>,
    reload: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let provider = RwSignal::new("openai_compatible".to_string());
    let label = RwSignal::new(String::new());
    let base_url = RwSignal::new(String::new());
    let api_key = RwSignal::new(String::new());
    let default_model = RwSignal::new(String::new());

    let create = move |ev: SubmitEvent| {
        ev.prevent_default();
        let Some(kind) = parse_enum::<ProviderKind>(&provider.get_untracked()) else {
            return;
        };
        let optional = |s: String| (!s.trim().is_empty()).then(|| s.trim().to_string());
        let req = CreateConnectionRequest {
            provider: kind,
            label: label.get_untracked(),
            base_url: optional(base_url.get_untracked()),
            api_key: api_key.get_untracked(),
            default_model: optional(default_model.get_untracked()),
        };
        spawn_local(async move {
            match api::create_connection(req).await {
                Ok(_) => {
                    // Clear the key from memory as soon as it is stored server-side.
                    api_key.set(String::new());
                    label.set(String::new());
                    reload();
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    let delete = move |id: String| {
        spawn_local(async move {
            match api::delete_connection(&id).await {
                Ok(()) => reload(),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    view! {
        <div class="card">
            <h2>"Connections"</h2>
            <p class="meta">"Your accounts with AI providers. Keys are encrypted on the server and never shown again."</p>
            <ul class="list compact">
                <For each=move || connections.get() key=|c| c.id.clone() children=move |c| {
                    let id = c.id.clone();
                    view! {
                        <li class="list-item">
                            <span class="title">{c.label.clone()}</span>
                            <span class="meta">{format!("{} · key {}", enum_str(c.provider), c.api_key_hint)}</span>
                            <button class="link danger" on:click=move |_| delete(id.clone())>"Delete"</button>
                        </li>
                    }
                }/>
            </ul>
            <form class="grid" on:submit=create>
                <label>"Provider"
                    <select bind:value=provider>
                        <option value="openai_compatible">"OpenAI-compatible (ChatGPT, OpenRouter, Groq, Ollama…)"</option>
                        <option value="anthropic">"Anthropic (Claude)"</option>
                        <option value="gemini">"Google Gemini"</option>
                    </select>
                </label>
                <label>"Label" <input bind:value=label required maxlength="50" placeholder="My OpenRouter"/></label>
                <label>"Base URL"
                    <input bind:value=base_url list="base-urls" placeholder="https://openrouter.ai/api/v1"
                        required=move || provider.get() == "openai_compatible"/>
                    <datalist id="base-urls">
                        <option value="https://api.openai.com/v1"/>
                        <option value="https://openrouter.ai/api/v1"/>
                        <option value="https://api.groq.com/openai/v1"/>
                        <option value="http://localhost:11434/v1"/>
                    </datalist>
                </label>
                <label>"API key" <input type="password" bind:value=api_key required autocomplete="off"/></label>
                <label>"Default model" <input bind:value=default_model placeholder="optional"/></label>
                <button class="primary" type="submit">"Add connection"</button>
            </form>
        </div>
    }
}

#[component]
fn Agents(
    agents: RwSignal<Vec<AgentDto>>,
    connections: RwSignal<Vec<ConnectionDto>>,
    error: RwSignal<Option<String>>,
    reload: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let connection_id = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let role = RwSignal::new("coder".to_string());
    let model = RwSignal::new(String::new());
    let system_prompt = RwSignal::new(String::new());

    let create = move |ev: SubmitEvent| {
        ev.prevent_default();
        let Some(role) = parse_enum::<AgentRole>(&role.get_untracked()) else {
            return;
        };
        let req = CreateAgentRequest {
            connection_id: connection_id.get_untracked(),
            name: name.get_untracked(),
            role,
            model: model.get_untracked(),
            system_prompt: system_prompt.get_untracked(),
            temperature: None,
        };
        spawn_local(async move {
            match api::create_agent(req).await {
                Ok(_) => {
                    name.set(String::new());
                    system_prompt.set(String::new());
                    reload();
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    let delete = move |id: String| {
        spawn_local(async move {
            match api::delete_agent(&id).await {
                Ok(()) => reload(),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    view! {
        <div class="card">
            <h2>"Agents"</h2>
            <ul class="list compact">
                <For each=move || agents.get() key=|a| a.id.clone() children=move |a| {
                    let id = a.id.clone();
                    view! {
                        <li class="list-item">
                            <span class="title">{format!("@{}", a.name)}</span>
                            <span class="meta">{format!("{} · {}", enum_str(a.role), a.model)}</span>
                            <button class="link danger" on:click=move |_| delete(id.clone())>"Delete"</button>
                        </li>
                    }
                }/>
            </ul>
            <Show
                when=move || !connections.with(Vec::is_empty)
                fallback=|| view! { <p class="meta">"Add a connection first."</p> }
            >
                <form class="grid" on:submit=create>
                    <label>"Connection"
                        <select bind:value=connection_id required>
                            <option value="">"Choose…"</option>
                            <For each=move || connections.get() key=|c| c.id.clone() children=move |c| view! {
                                <option value=c.id.clone()>{c.label.clone()}</option>
                            }/>
                        </select>
                    </label>
                    <label>"Name (used as @name)"
                        <input bind:value=name required maxlength="32" pattern="[A-Za-z0-9_-]+" placeholder="coder"/>
                    </label>
                    <label>"Role"
                        <select bind:value=role>
                            <option value="lead">"Lead"</option>
                            <option value="coder">"Coder"</option>
                            <option value="reviewer">"Reviewer"</option>
                            <option value="custom">"Custom"</option>
                        </select>
                    </label>
                    <label>"Model" <input bind:value=model required maxlength="100" placeholder="e.g. gpt-4o-mini"/></label>
                    <label class="wide">"System prompt"
                        <textarea rows="3" bind:value=system_prompt maxlength="4000"
                            placeholder="You are a careful senior reviewer…"></textarea>
                    </label>
                    <button class="primary" type="submit">"Add agent"</button>
                </form>
            </Show>
        </div>
    }
}
