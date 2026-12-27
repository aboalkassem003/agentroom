use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use leptos_router::{components::Redirect, hooks::use_navigate};

use crate::{api, app::use_session, pages::ErrorBanner};

#[component]
pub fn LoginPage() -> impl IntoView {
    let session = use_session();
    let navigate = use_navigate();

    let registering = RwSignal::new(false);
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        let navigate = navigate.clone();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let (e, p) = (email.get_untracked(), password.get_untracked());
            let result = if registering.get_untracked() {
                match api::register(e.clone(), p.clone(), name.get_untracked()).await {
                    Ok(_) => api::login(e, p).await,
                    Err(err) => Err(err),
                }
            } else {
                api::login(e, p).await
            };
            busy.set(false);
            match result {
                Ok(user) => {
                    session.set(Some(user));
                    navigate("/", Default::default());
                }
                Err(err) => error.set(Some(err.message)),
            }
        });
    };

    view! {
        <Show when=move || session.user().is_some()>
            <Redirect path="/"/>
        </Show>
        <section class="card narrow">
            <h1>{move || if registering.get() { "Create account" } else { "Log in" }}</h1>
            <ErrorBanner error/>
            <form class="stack" on:submit=submit>
                <Show when=move || registering.get()>
                    <label>"Name" <input bind:value=name required maxlength="80" autocomplete="name"/></label>
                </Show>
                <label>"Email" <input type="email" bind:value=email required autocomplete="email"/></label>
                <label>
                    "Password"
                    <input type="password" bind:value=password required minlength="8"
                        autocomplete=move || if registering.get() { "new-password" } else { "current-password" }/>
                </label>
                <button class="primary" type="submit" disabled=busy>
                    {move || if registering.get() { "Create account" } else { "Log in" }}
                </button>
            </form>
            <button class="link" on:click=move |_| registering.update(|r| *r = !*r)>
                {move || if registering.get() { "I already have an account" } else { "New here? Create an account" }}
            </button>
        </section>
    }
}
