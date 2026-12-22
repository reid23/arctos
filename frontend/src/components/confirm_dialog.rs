//! In-app replacement for `window.confirm`, which mobile browsers often block.
//! Mount to open; the caller unmounts it from both `on_confirm` and `on_cancel`.

use super::{Modal, ModalKind};
use dioxus::prelude::*;

#[component]
pub fn ConfirmDialog(
    id: String,
    title: String,
    message: String,
    confirm_label: String,
    #[props(default = true)] destructive: bool,
    on_confirm: EventHandler<()>,
    on_cancel: EventHandler<()>,
) -> Element {
    let title_id = format!("{id}-title");
    let message_id = format!("{id}-message");
    let cancel_id = format!("{id}-cancel");
    rsx! {
        Modal {
            id,
            labelled_by: title_id.clone(),
            described_by: Some(message_id.clone()),
            initial_focus_id: Some(cancel_id.clone()),
            kind: ModalKind::AlertDialog,
            on_close: move |_| on_cancel.call(()),
            div { class: "modal-header",
                h2 { id: title_id, class: "modal-title h5", tabindex: "-1", "{title}" }
            }
            div { class: "modal-body",
                p { id: message_id, class: "mb-0", style: "white-space: pre-line;", "{message}" }
            }
            div { class: "modal-footer",
                button { id: cancel_id, r#type: "button", class: "btn btn-secondary", onclick: move |_| on_cancel.call(()), "Cancel" }
                button {
                    r#type: "button",
                    class: if destructive { "btn btn-danger" } else { "btn btn-primary" },
                    onclick: move |_| on_confirm.call(()),
                    "{confirm_label}"
                }
            }
        }
    }
}
