pub mod chat;
pub mod groups;
pub mod login;
pub mod settings;

use leptos::prelude::*;

/// Red banner for the last error, if any.
#[component]
pub fn ErrorBanner(error: RwSignal<Option<String>>) -> impl IntoView {
    view! {
        <Show when=move || error.get().is_some()>
            <div class="error" role="alert" on:click=move |_| error.set(None)>
                {move || error.get().unwrap_or_default()}
            </div>
        </Show>
    }
}
