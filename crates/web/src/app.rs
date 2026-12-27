use agentroom_shared::UserDto;
use leptos::{prelude::*, task::spawn_local};
use leptos_router::{
    components::{A, Redirect, Route, Router, Routes},
    path,
};

use crate::{api, pages};

/// `None` while checking the session, then `Some(None)` (logged out) or `Some(Some(user))`.
#[derive(Clone, Copy)]
pub struct Session(pub RwSignal<Option<Option<UserDto>>>);

impl Session {
    pub fn user(&self) -> Option<UserDto> {
        self.0.get().flatten()
    }
    pub fn set(&self, user: Option<UserDto>) {
        self.0.set(Some(user));
    }
}

pub fn use_session() -> Session {
    expect_context::<Session>()
}

#[component]
pub fn App() -> impl IntoView {
    let session = Session(RwSignal::new(None));
    provide_context(session);

    spawn_local(async move {
        session.set(api::me().await.ok());
    });

    view! {
        <Router>
            <Header/>
            <main class="main">
                <Routes fallback=|| view! { <p class="empty">"Page not found."</p> }>
                    <Route path=path!("/login") view=pages::login::LoginPage/>
                    <Route path=path!("/") view=|| view! { <Protected><pages::groups::GroupsPage/></Protected> }/>
                    <Route path=path!("/groups/:id") view=|| view! { <Protected><pages::chat::ChatPage/></Protected> }/>
                    <Route path=path!("/settings") view=|| view! { <Protected><pages::settings::SettingsPage/></Protected> }/>
                </Routes>
            </main>
        </Router>
    }
}

#[component]
fn Header() -> impl IntoView {
    let session = use_session();
    let logout = move |_| {
        spawn_local(async move {
            let _ = api::logout().await;
            session.set(None);
        });
    };

    view! {
        <header class="topbar">
            <A href="/" attr:class="brand">"AgentRoom"</A>
            <Show when=move || session.user().is_some()>
                <nav class="topnav">
                    <A href="/">"Groups"</A>
                    <A href="/settings">"Settings"</A>
                    <button class="link" on:click=logout>"Log out"</button>
                </nav>
            </Show>
        </header>
    }
}

/// Renders children only for a logged-in user; sends everyone else to /login.
#[component]
fn Protected(children: ChildrenFn) -> impl IntoView {
    let session = use_session();
    move || match session.0.get() {
        None => view! { <p class="empty">"Loading…"</p> }.into_any(),
        Some(None) => view! { <Redirect path="/login"/> }.into_any(),
        Some(Some(_)) => children().into_any(),
    }
}
