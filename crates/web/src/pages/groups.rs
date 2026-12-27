use agentroom_shared::{GroupDto, GroupMode};
use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use leptos_router::{components::A, hooks::use_navigate};

use crate::{api, pages::ErrorBanner};

#[component]
pub fn GroupsPage() -> impl IntoView {
    let groups = RwSignal::new(None::<Vec<GroupDto>>);
    let error = RwSignal::new(None::<String>);
    let new_name = RwSignal::new(String::new());
    let navigate = use_navigate();

    spawn_local(async move {
        match api::list_groups().await {
            Ok(list) => groups.set(Some(list)),
            Err(e) => error.set(Some(e.message)),
        }
    });

    let create = move |ev: SubmitEvent| {
        ev.prevent_default();
        let name = new_name.get_untracked().trim().to_string();
        if name.is_empty() {
            return;
        }
        let navigate = navigate.clone();
        spawn_local(async move {
            match api::create_group(name).await {
                Ok(group) => navigate(&format!("/groups/{}", group.id), Default::default()),
                Err(e) => error.set(Some(e.message)),
            }
        });
    };

    view! {
        <section class="page">
            <h1>"Groups"</h1>
            <ErrorBanner error/>
            <form class="row" on:submit=create>
                <input placeholder="New group, e.g. Build a CLI" bind:value=new_name maxlength="80"/>
                <button class="primary" type="submit">"Create"</button>
            </form>
            {move || match groups.get() {
                None => view! { <p class="empty">"Loading…"</p> }.into_any(),
                Some(list) if list.is_empty() => view! {
                    <p class="empty">
                        "No groups yet. Add a connection and some agents in "
                        <A href="/settings">"Settings"</A>
                        ", then create a group."
                    </p>
                }.into_any(),
                Some(list) => view! {
                    <ul class="list">
                        {list.into_iter().map(|g| view! {
                            <li>
                                <A href=format!("/groups/{}", g.id) attr:class="list-item">
                                    <span class="title">{g.name.clone()}</span>
                                    <span class="meta">
                                        {format!("{} agents · {}", g.members.len(), match g.mode {
                                            GroupMode::MentionOnly => "mention only",
                                            GroupMode::LeadReview => "lead review",
                                        })}
                                        {g.paused.then_some(" · paused")}
                                    </span>
                                </A>
                            </li>
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </section>
    }
}
