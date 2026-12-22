//! Polished Material 3 Expressive Dialogs:
//! - `render_new_chat_dialog`: Full-width segmented DM/Group toggle, clean single-placeholder fields, tonal member picker
//! - `render_invite_link_dialog`, `render_add_contacts_dialog`, `render_forward_message_dialog`, `render_read_receipts_dialog`

use crate::app::HushpeerApp;
use crate::avatar::render_tonal_avatar;
use crate::frame_pace;
use crate::sidebar::format_short_time;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use hushpeer_core::bidi_labels::{embed_name, embed_words};
use hushpeer_core::{ConvKind, DeliveryState, GroupRole};

/// A dialog's supporting text with names in it, as the kit draws its own (`supporting_text`
/// takes a plain string, whose wrapping cuts a right-to-left name in its middle).
fn supporting_line(text: &str) -> Div {
    div()
        .w_full()
        .px(px(24.0))
        .pb(px(16.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
        .child(crate::render_label(text))
}

pub fn render_new_chat_dialog(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let is_group = app.new_chat_is_group;
    let mode_pos = motion::token_value(
        "new-chat-mode-pos",
        if is_group { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let peers: Vec<_> = app
        .store
        .users
        .iter()
        .filter(|u| u.id != app.store.me)
        .collect();

    MaterialDialog::new("new-chat-dialog")
        .modal(app.new_chat_dialog_open)
        .width(460.0)
        .close_button("Close dialog")
        .icon(gpui_kit_material::icons::Icon::from(if is_group {
            Symbol::GROUPS
        } else {
            Symbol::PERSON_ADD
        }))
        .headline(if is_group {
            "Create Expressive Group"
        } else {
            "Start Direct Chat"
        })
        .supporting_text(if is_group {
            "Create a shared room with tonal member avatars and instant virtualized history."
        } else {
            "Start a private 1-on-1 conversation."
        })
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(24.0))
                .pt(px(4.0))
                .pb(px(8.0))
                .gap(px(16.0))
                // Full-width M3 segmented mode selector with gliding spring pill
                .child(
                    div()
                        .w_full()
                        .p(px(4.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER))
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .w_full()
                                .h(px(36.0))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .w(relative(0.5))
                                        .left(relative((mode_pos * 0.5).clamp(0.0, 0.5)))
                                        .rounded_full()
                                        .bg(color(ColorRole::SECONDARY_CONTAINER)),
                                )
                                .child(
                                    mode_pill(
                                        "mode-dm",
                                        Symbol::PERSON,
                                        "Direct Message",
                                        !is_group,
                                        window,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_chat_is_group = false;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    mode_pill(
                                        "mode-group",
                                        Symbol::GROUPS,
                                        "Group Chat",
                                        is_group,
                                        window,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_chat_is_group = true;
                                        cx.notify();
                                    })),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .child(
                            crate::smart_input::text_field("dialog-name-input", &app.dialog_name_state, cx)
                                .w_full()
                                .outlined()
                                .label(if is_group { "Group name" } else { "Contact name" })
                                .placeholder(if is_group {
                                    "e.g. Late Night Vinyl"
                                } else {
                                    "e.g. Jordan Lee"
                                }),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .child(
                            crate::smart_input::text_field("dialog-desc-input", &app.dialog_desc_state, cx)
                                .w_full()
                                .outlined()
                                .label(if is_group {
                                    "Group description"
                                } else {
                                    "Handle (optional)"
                                })
                                .placeholder(if is_group {
                                    "Shared photos, setlists & tracks"
                                } else {
                                    "@jordan"
                                }),
                        ),
                )
                .when(is_group, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p(px(12.0))
                            .gap(px(10.0))
                            .rounded(px(16.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child("Select members"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(color(ColorRole::PRIMARY))
                                            .child(format!(
                                                "{} selected",
                                                app.dialog_selected_members.len()
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .children(peers.into_iter().map(|u| {
                                        let uid = u.id;
                                        let selected = app.dialog_selected_members.contains(&uid);
                                        let initials = u.initials.clone();
                                        let slot = u.tone_slot;
                                        let name = u.name.clone();
                                        div()
                                            .id(("pick-member", uid.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .pl(px(6.0))
                                            .pr(px(12.0))
                                            .py(px(5.0))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .bg(if selected {
                                                color(ColorRole::PRIMARY_CONTAINER)
                                            } else {
                                                color(ColorRole::SURFACE_CONTAINER_HIGH)
                                            })
                                            .border_1()
                                            .border_color(if selected {
                                                color(ColorRole::PRIMARY)
                                            } else {
                                                color(ColorRole::OUTLINE_VARIANT).opacity(0.45)
                                            })
                                            .child(render_tonal_avatar(
                                                ("pick-av", uid.0),
                                                initials,
                                                slot,
                                                24.0,
                                                None,
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(if selected {
                                                        FontWeight::BOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(if selected {
                                                        color(ColorRole::ON_PRIMARY_CONTAINER)
                                                    } else {
                                                        color(ColorRole::ON_SURFACE)
                                                    })
                                                    .child(crate::render_name(&name)),
                                            )
                                            .when(selected, |d| {
                                                d.child(
                                                    gpui_kit_material::icons::Icon::from(
                                                        Symbol::CHECK,
                                                    )
                                                    .size(px(14.0))
                                                    .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(pos) = this
                                                    .dialog_selected_members
                                                    .iter()
                                                    .position(|id| *id == uid)
                                                {
                                                    this.dialog_selected_members.remove(pos);
                                                } else {
                                                    this.dialog_selected_members.push(uid);
                                                }
                                                cx.notify();
                                            }))
                                    })),
                            ),
                    )
                }),
        )
        .action(
            MaterialButton::new("dialog-cancel")
                .variant(ButtonVariant::Text)
                .child("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.new_chat_dialog_open = false;
                    cx.notify();
                })),
        )
        .action(
            MaterialButton::new("dialog-create")
                .variant(ButtonVariant::Filled)
                .child(if is_group { "Create Group" } else { "Start Chat" })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.submit_new_chat_dialog(window, cx);
                })),
        )
        .on_dismiss({
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.new_chat_dialog_open = false;
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

fn mode_pill(
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    label: &'static str,
    selected: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let (_, sel_e) = frame_pace::sample_selected(eid.clone(), selected, window, cx);
    let fg = blend(
        color(ColorRole::ON_SURFACE_VARIANT),
        color(ColorRole::ON_SECONDARY_CONTAINER),
        sel_e,
    );
    frame_pace::bind_interactive(
        div()
            .id(eid)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .flex_1()
            .h_full()
            .gap(px(7.0))
            .rounded_full()
            .bg(color(ColorRole::ON_SURFACE).opacity(im.hover * 0.06 * (1.0 - sel_e)))
            .cursor_pointer()
            .child(
                gpui_kit_material::icons::Icon::from(symbol)
                    .size(px(16.0))
                    .color(fg),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(if selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .child(label),
            ),
        im_state,
    )
}

/// Material 3 Expressive Group Invite Link Dialog:
/// Shows the group's shareable invite URL in a tonal container with one-click Copy and
/// Admin/Owner-gated Reset link actions.
pub fn render_invite_link_dialog(
    app: &HushpeerApp,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv = app.store.conv(app.active_conv).filter(|c| c.is_group());
    let group_title = conv.map_or_else(|| "this group".to_string(), |c| c.title.clone());
    let invite_url = conv.map_or_else(String::new, |c| c.invite_link());
    let can_reset = conv.is_some_and(|c| c.can_manage_group(app.store.me));
    let copied = app.invite_link_copied;

    let link_sym = Symbol::named("link").unwrap_or(Symbol::SEARCH);
    let copy_sym = Symbol::named("content_copy").unwrap_or(Symbol::CHECK);
    let refresh_sym = Symbol::named("refresh").unwrap_or(Symbol::CLOSE);

    let mut dlg = MaterialDialog::new("invite-link-dialog")
        .modal(app.invite_link_dialog_open)
        .width(440.0)
        .close_button("Close invite dialog")
        .icon(gpui_kit_material::icons::Icon::from(link_sym))
        .headline("Invite via link")
        .content(supporting_line(&format!(
            "Anyone on Hushpeer with this link can join \"{}\".",
            embed_name(&group_title)
        )))
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(24.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(16.0))
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                        .child(
                            gpui_kit_material::icons::Icon::from(link_sym)
                                .size(px(20.0))
                                .color(color(ColorRole::PRIMARY)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(ColorRole::PRIMARY))
                                .child(invite_url),
                        ),
                )
                .when(copied, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(4.0))
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::CHECK)
                                    .size(px(15.0))
                                    .color(color(ColorRole::PRIMARY)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(ColorRole::PRIMARY))
                                    .child("Invite link copied to clipboard"),
                            ),
                    )
                }),
        );

    if can_reset {
        dlg = dlg.action(
            MaterialButton::new("invite-reset-btn")
                .variant(ButtonVariant::Text)
                .icon(gpui_kit_material::icons::Icon::from(refresh_sym))
                .child("Reset link")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reset_active_invite_link(cx);
                })),
        );
    }

    dlg.action(
        MaterialButton::new("invite-copy-btn")
            .variant(ButtonVariant::Filled)
            .icon(gpui_kit_material::icons::Icon::from(if copied {
                Symbol::CHECK
            } else {
                copy_sym
            }))
            .child(if copied { "Copied" } else { "Copy link" })
            .on_click(cx.listener(|this, _, _, cx| {
                this.copy_active_invite_link(cx);
            })),
    )
    .on_dismiss({
        let view = cx.entity();
        move |_, cx| {
            view.update(cx, |this, cx| {
                this.invite_link_dialog_open = false;
                this.invite_link_copied = false;
                cx.notify();
            });
        }
    })
    .into_any_element()
}

/// Material 3 Expressive Add from Contacts Dialog:
/// Multi-select segmented contact list for adding existing Hushpeer contacts to the active group.
pub fn render_add_contacts_dialog(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv = app.store.conv(app.active_conv).filter(|c| c.is_group());
    let group_title = conv.map_or_else(|| "this group".to_string(), |c| c.title.clone());
    let existing_members: Vec<_> = conv
        .and_then(|c| match &c.kind {
            ConvKind::Group { members, .. } => Some(members.iter().map(|(id, _)| *id).collect()),
            ConvKind::Direct { .. } => None,
        })
        .unwrap_or_default();

    let candidates: Vec<_> = app
        .store
        .users
        .iter()
        .filter(|u| u.id != app.store.me && !existing_members.contains(&u.id))
        .collect();
    let total = candidates.len();
    let sel_count = app.add_contacts_selected.len();

    let group_add_sym = Symbol::named("group_add").unwrap_or(Symbol::PERSON_ADD);
    let check_circle_sym = Symbol::named("check_circle").unwrap_or(Symbol::CHECK);
    let base_row = color(ColorRole::SURFACE_CONTAINER_HIGH);
    let hover_row = blend(base_row, color(ColorRole::ON_SURFACE), 0.08);
    let selected_row = color(ColorRole::PRIMARY_CONTAINER);

    let list_body: AnyElement = if candidates.is_empty() {
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .w_full()
            .py(px(24.0))
            .px(px(16.0))
            .gap(px(6.0))
            .rounded(px(16.0))
            .bg(color(ColorRole::SURFACE_CONTAINER))
            .child(
                gpui_kit_material::icons::Icon::from(Symbol::GROUPS)
                    .size(px(26.0))
                    .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.6)),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child("All contacts are already in this group"),
            )
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(2.0))
            .children(candidates.into_iter().enumerate().map(|(i, u)| {
                let uid = u.id;
                let selected = app.add_contacts_selected.contains(&uid);
                let (r_tl, r_tr, r_bl, r_br) = if total <= 1 {
                    (16.0, 16.0, 16.0, 16.0)
                } else if i == 0 {
                    (16.0, 16.0, 4.0, 4.0)
                } else if i + 1 == total {
                    (4.0, 4.0, 16.0, 16.0)
                } else {
                    (4.0, 4.0, 4.0, 4.0)
                };
                let rid = ("add-contact-row", uid.0);
                let (im, im_state) = frame_pace::sample_interactive(rid, window, cx);
                let (_, sel_e) = frame_pace::sample_selected(rid, selected, window, cx);
                let base_bg = blend(base_row, selected_row, sel_e);
                let bg = blend(
                    base_bg,
                    hover_row,
                    im.blend_factor() * (1.0 - sel_e * 0.75),
                );
                let name_fg = blend(
                    color(ColorRole::ON_SURFACE),
                    color(ColorRole::ON_PRIMARY_CONTAINER),
                    sel_e,
                );
                let sub_fg = blend(
                    color(ColorRole::ON_SURFACE_VARIANT),
                    color(ColorRole::ON_PRIMARY_CONTAINER).opacity(0.8),
                    sel_e,
                );

                frame_pace::bind_interactive(
                    div()
                        .id(rid)
                        .flex()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded_tl(px(im.morph_radius(r_tl, 16.0)))
                        .rounded_tr(px(im.morph_radius(r_tr, 16.0)))
                        .rounded_bl(px(im.morph_radius(r_bl, 16.0)))
                        .rounded_br(px(im.morph_radius(r_br, 16.0)))
                        .bg(bg)
                        .cursor_pointer(),
                    im_state,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_add_contact_selection(uid, cx);
                }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(12.0))
                            .child(render_tonal_avatar(
                                ("add-c-av", uid.0),
                                u.initials.clone(),
                                u.tone_slot,
                                36.0,
                                None,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(name_fg)
                                                    .child(crate::render_name(&u.name)),
                                            )
                                            .when(u.online, |d| {
                                                d.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .size(px(7.0))
                                                        .rounded_full()
                                                        .bg(color(ColorRole::SUCCESS)),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(11.5))
                                            .text_color(sub_fg)
                                            .child(crate::render_label(&format!("{} · {}", embed_name(&u.handle), embed_words(&u.status_text)))),
                                    ),
                            ),
                    )
                    .child(if selected {
                        gpui_kit_material::icons::Icon::from(check_circle_sym)
                            .size(px(20.0))
                            .color(color(ColorRole::ON_PRIMARY_CONTAINER))
                            .into_any_element()
                    } else {
                        div()
                            .size(px(18.0))
                            .rounded_full()
                            .border_2()
                            .border_color(color(ColorRole::OUTLINE_VARIANT))
                            .into_any_element()
                    })
            }))
            .into_any_element()
    };

    let add_label = match sel_count {
        0 => "Add members".to_string(),
        1 => "Add 1 member".to_string(),
        n => format!("Add {n} members"),
    };

    MaterialDialog::new("add-contacts-dialog")
        .modal(app.add_contacts_dialog_open)
        .width(440.0)
        .close_button("Close contacts dialog")
        .icon(gpui_kit_material::icons::Icon::from(group_add_sym))
        .headline("Add from contacts")
        .content(supporting_line(&format!("Choose contacts to add to \"{}\".", embed_name(&group_title))))
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(24.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .child(list_body),
        )
        .action(
            MaterialButton::new("add-contacts-cancel")
                .variant(ButtonVariant::Text)
                .child("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.add_contacts_dialog_open = false;
                    this.add_contacts_selected.clear();
                    cx.notify();
                })),
        )
        .action(
            MaterialButton::new("add-contacts-submit")
                .variant(ButtonVariant::Filled)
                .disabled(sel_count == 0)
                .child(add_label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.submit_add_contacts(cx);
                })),
        )
        .on_dismiss({
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.add_contacts_dialog_open = false;
                    this.add_contacts_selected.clear();
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

/// Material 3 Expressive Forward Message Dialog:
/// Shows a quoted message preview and a multi-select M3E segmented list of eligible chats.
pub fn render_forward_message_dialog(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let _ = window;
    let is_open = app.forward_dialog_msg.is_some();
    let (from_cid, preview_sender, preview_text) = app
        .forward_dialog_msg
        .and_then(|(cid, mid)| {
            let conv = app.store.conv(cid)?;
            let idx = conv.find_msg_index(mid)?;
            let m = &conv.messages[idx];
            let sender = app
                .store
                .user(m.sender_id())
                .map_or("Someone", |u| u.name.as_str())
                .to_string();
            let raw = app.store.arena.get(m.text_span());
            let snippet = crate::bidi::preview(m.kind(), raw);
            Some((Some(cid), sender, snippet))
        })
        .unwrap_or_else(|| (None, String::new(), String::new()));

    let eligible_convs: Vec<_> = app
        .store
        .convs
        .iter()
        .filter(|c| c.can_user_send(app.store.me))
        .collect();
    let total = eligible_convs.len();
    let sel_count = app.forward_selected_convs.len();

    let forward_sym = Symbol::named("forward").unwrap_or(Symbol::REPLY);
    let check_circle_sym = Symbol::named("check_circle").unwrap_or(Symbol::CHECK);
    let base_row = color(ColorRole::SURFACE_CONTAINER_LOW);
    let hover_row = blend(base_row, color(ColorRole::ON_SURFACE), 0.08);
    let selected_row = color(ColorRole::PRIMARY_CONTAINER);

    let list_body: AnyElement = if eligible_convs.is_empty() {
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .w_full()
            .py(px(24.0))
            .px(px(16.0))
            .gap(px(6.0))
            .rounded(px(16.0))
            .bg(color(ColorRole::SURFACE_CONTAINER))
            .child(
                gpui_kit_material::icons::Icon::from(Symbol::FORUM)
                    .size(px(24.0))
                    .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.6)),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child("No available chats to forward to"),
            )
            .into_any_element()
    } else {
        div()
            .id("forward-conv-list")
            .flex()
            .flex_col()
            .w_full()
            .max_h(px(284.0))
            .overflow_y_scroll()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .gap(px(2.0))
            .children(eligible_convs.into_iter().enumerate().map(|(i, conv)| {
                let cid = conv.id;
                let selected = app.forward_selected_convs.contains(&cid);
                let (r_tl, r_tr, r_bl, r_br) = if total <= 1 {
                    (16.0, 16.0, 16.0, 16.0)
                } else if i == 0 {
                    (16.0, 16.0, 4.0, 4.0)
                } else if i + 1 == total {
                    (4.0, 4.0, 16.0, 16.0)
                } else {
                    (4.0, 4.0, 4.0, 4.0)
                };
                let fid = ("fwd-conv-row", cid.0);
                let (im, im_state) = frame_pace::sample_interactive(fid, window, cx);
                let (_, sel_e) = frame_pace::sample_selected(fid, selected, window, cx);
                let base_bg = blend(base_row, selected_row, sel_e);
                let bg = blend(
                    base_bg,
                    hover_row,
                    im.blend_factor() * (1.0 - sel_e * 0.75),
                );
                let title_fg = blend(
                    color(ColorRole::ON_SURFACE),
                    color(ColorRole::ON_PRIMARY_CONTAINER),
                    sel_e,
                );
                let sub_fg = blend(
                    color(ColorRole::ON_SURFACE_VARIANT),
                    color(ColorRole::ON_PRIMARY_CONTAINER).opacity(0.8),
                    sel_e,
                );

                let (avatar_el, subtitle): (AnyElement, String) = match &conv.kind {
                    ConvKind::Direct { peer, .. } => {
                        let user = app.store.user(*peer);
                        let initials = user.map_or_else(|| "?".to_string(), |u| u.initials.clone());
                        let slot = user.map_or(0, |u| u.tone_slot);
                        let sub = if from_cid == Some(cid) {
                            "Direct message · Current chat".to_string()
                        } else {
                            user.map_or_else(|| "Direct message".to_string(), |u| u.handle.clone())
                        };
                        (
                            render_tonal_avatar(("fwd-av", cid.0), initials, slot, 36.0, None)
                                .into_any_element(),
                            sub,
                        )
                    }
                    ConvKind::Group { members, .. } => {
                        let count = members.len();
                        let sub = if from_cid == Some(cid) {
                            format!("{count} members · Current chat")
                        } else {
                            format!("{count} members")
                        };
                        let av = div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .size(px(36.0))
                            .rounded_full()
                            .bg(color(ColorRole::SECONDARY_CONTAINER))
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::GROUPS)
                                    .size(px(18.0))
                                    .color(color(ColorRole::ON_SECONDARY_CONTAINER)),
                            )
                            .into_any_element();
                        (av, sub)
                    }
                };

                frame_pace::bind_interactive(
                    div()
                        .id(fid)
                        .flex()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded_tl(px(im.morph_radius(r_tl, 16.0)))
                        .rounded_tr(px(im.morph_radius(r_tr, 16.0)))
                        .rounded_bl(px(im.morph_radius(r_bl, 16.0)))
                        .rounded_br(px(im.morph_radius(r_br, 16.0)))
                        .bg(bg)
                        .cursor_pointer(),
                    im_state,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_forward_conv(cid, cx);
                }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(12.0))
                            .child(avatar_el)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(title_fg)
                                            .child(crate::render_name(&conv.title)),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(11.5))
                                            .text_color(sub_fg)
                                            .child(crate::render_label(&subtitle)),
                                    ),
                            ),
                    )
                    .child(if selected {
                        gpui_kit_material::icons::Icon::from(check_circle_sym)
                            .size(px(20.0))
                            .color(color(ColorRole::ON_PRIMARY_CONTAINER))
                            .into_any_element()
                    } else {
                        div()
                            .size(px(18.0))
                            .rounded_full()
                            .border_2()
                            .border_color(color(ColorRole::OUTLINE_VARIANT))
                            .into_any_element()
                    })
            }))
            .into_any_element()
    };

    let fwd_label = match sel_count {
        0 => "Forward".to_string(),
        1 => "Forward to 1 chat".to_string(),
        n => format!("Forward to {n} chats"),
    };

    MaterialDialog::new("forward-message-dialog")
        .modal(is_open)
        .width(440.0)
        .close_button("Close forward dialog")
        .icon(gpui_kit_material::icons::Icon::from(forward_sym))
        .headline("Forward message")
        .supporting_text("Choose one or more chats to forward this message to.")
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(24.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .gap(px(12.0))
                .when(!preview_text.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .gap(px(10.0))
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(16.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(3.5))
                                    .h(px(32.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::PRIMARY))
                                            .child(crate::render_name(&preview_sender)),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(12.5))
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child(crate::render_preview(preview_text)),
                                    ),
                            ),
                    )
                })
                .child(list_body),
        )
        .action(
            MaterialButton::new("forward-cancel-btn")
                .variant(ButtonVariant::Text)
                .child("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.forward_dialog_msg = None;
                    this.forward_selected_convs.clear();
                    cx.notify();
                })),
        )
        .action(
            MaterialButton::new("forward-submit-btn")
                .variant(ButtonVariant::Filled)
                .disabled(sel_count == 0)
                .icon(gpui_kit_material::icons::Icon::from(forward_sym))
                .child(fwd_label)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.submit_forward_message(window, cx);
                })),
        )
        .on_dismiss({
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.forward_dialog_msg = None;
                    this.forward_selected_convs.clear();
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

/// Material 3 Expressive Read-By / Message Info Dialog (outgoing self-sent messages):
/// Displays message preview, sent/edited/delivery metadata, and M3E segmented lists of
/// members who have read the message vs members it has been delivered to.
pub fn render_read_receipts_dialog(
    app: &HushpeerApp,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let is_open = app.read_receipts_dialog_msg.is_some();
    let done_all_sym = Symbol::named("done_all").unwrap_or(Symbol::CHECK);
    let done_sym = Symbol::named("done").unwrap_or(Symbol::CHECK);
    let base_row = color(ColorRole::SURFACE_CONTAINER_LOW);

    let info = app.read_receipts_dialog_msg.and_then(|(cid, mid)| {
        let conv = app.store.conv(cid)?;
        let idx = conv.find_msg_index(mid)?;
        let m = conv.messages[idx];
        let receipts = app.store.message_read_receipts(cid, mid)?;
        let raw = app.store.arena.get(m.text_span());
        // The card has room for the whole message, in its own paragraphs.
        let preview = if hushpeer_core::AttachmentData::decode(m.kind(), raw).is_some() {
            crate::render_preview(crate::bidi::preview(m.kind(), raw))
        } else {
            crate::render_flag_text(hushpeer_core::summarize_message_preview(m.kind(), raw))
        };
        let is_group = conv.is_group();
        let roles: Vec<(hushpeer_core::UserId, GroupRole)> = match &conv.kind {
            ConvKind::Group { members, .. } => members.clone(),
            ConvKind::Direct { .. } => Vec::new(),
        };
        Some((preview, m.is_edited(), m.is_forwarded(), is_group, roles, receipts))
    });

    let supporting = if let Some((_, _, _, is_group, _, ref receipts)) = info {
        if is_group {
            let total = receipts.total_recipients();
            if !receipts.read_by.is_empty() {
                format!("Read by {} of {total} members", receipts.read_by.len())
            } else if !receipts.delivered_to.is_empty() {
                format!("Delivered to {} members", receipts.delivered_to.len())
            } else {
                "Sent to group".to_string()
            }
        } else if let Some((uid, ts)) = receipts.read_by.first() {
            let name = app
                .store
                .user(*uid)
                .map_or("Recipient", |u| u.name.as_str());
            format!("Read by {} at {}", embed_name(name), format_short_time(*ts))
        } else if let Some((uid, ts)) = receipts.delivered_to.first() {
            let name = app
                .store
                .user(*uid)
                .map_or("Recipient", |u| u.name.as_str());
            format!("Delivered to {} at {}", embed_name(name), format_short_time(*ts))
        } else {
            "Sent — waiting for delivery".to_string()
        }
    } else {
        String::new()
    };

    let render_receipt_rows = |entries: &[(hushpeer_core::UserId, u32)],
                               is_read: bool,
                               is_group: bool,
                               roles: &[(hushpeer_core::UserId, GroupRole)],
                               id_prefix: &'static str|
     -> AnyElement {
        let total = entries.len();
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(2.0))
            .children(entries.iter().enumerate().map(|(i, &(uid, ts))| {
                let (r_tl, r_tr, r_bl, r_br) = if total <= 1 {
                    (16.0, 16.0, 16.0, 16.0)
                } else if i == 0 {
                    (16.0, 16.0, 4.0, 4.0)
                } else if i + 1 == total {
                    (4.0, 4.0, 16.0, 16.0)
                } else {
                    (4.0, 4.0, 4.0, 4.0)
                };
                let user = app.store.user(uid);
                let name = user.map_or_else(|| "Member".to_string(), |u| u.name.clone());
                let handle = user.map_or_else(String::new, |u| u.handle.clone());
                let initials = user.map_or_else(|| "?".to_string(), |u| u.initials.clone());
                let slot = user.map_or(0, |u| u.tone_slot);
                let online = user.is_some_and(|u| u.online);
                let role_label = if is_group {
                    roles.iter().find(|(id, _)| *id == uid).and_then(|(_, r)| match r {
                        GroupRole::Owner => Some("Owner"),
                        GroupRole::Admin => Some("Admin"),
                        GroupRole::Member => None,
                    })
                } else {
                    None
                };
                let tick_color = if is_read {
                    color(ColorRole::PRIMARY)
                } else {
                    color(ColorRole::ON_SURFACE_VARIANT)
                };

                div()
                    .id((id_prefix, uid.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded_tl(px(r_tl))
                    .rounded_tr(px(r_tr))
                    .rounded_bl(px(r_bl))
                    .rounded_br(px(r_br))
                    .bg(base_row)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(10.0))
                            .child(render_tonal_avatar(
                                (id_prefix, uid.0 + 10_000),
                                initials,
                                slot,
                                32.0,
                                None,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(color(ColorRole::ON_SURFACE))
                                                    .child(crate::render_name(&name)),
                                            )
                                            .when(online, |d| {
                                                d.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .size(px(7.0))
                                                        .rounded_full()
                                                        .bg(color(ColorRole::SUCCESS)),
                                                )
                                            })
                                            .when_some(role_label, |d, rl| {
                                                d.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px(px(6.0))
                                                        .py(px(1.0))
                                                        .rounded_full()
                                                        .bg(color(ColorRole::SECONDARY_CONTAINER))
                                                        .text_size(px(10.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(
                                                            ColorRole::ON_SECONDARY_CONTAINER,
                                                        ))
                                                        .child(rl),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(11.5))
                                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                            .child(crate::render_label(&handle)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(5.0))
                            .child(
                                gpui_kit_material::icons::Icon::from(done_all_sym)
                                    .size(px(16.0))
                                    .color(tick_color),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(format_short_time(ts)),
                            ),
                    )
            }))
            .into_any_element()
    };

    let body: AnyElement = if let Some((
        preview,
        is_edited,
        is_forwarded,
        is_group,
        roles,
        receipts,
    )) = info
    {
        let (status_label, status_sym, status_bg, status_fg) = match receipts.delivery {
            DeliveryState::Read => (
                "Read",
                done_all_sym,
                color(ColorRole::PRIMARY_CONTAINER),
                color(ColorRole::ON_PRIMARY_CONTAINER),
            ),
            DeliveryState::Delivered => (
                "Delivered",
                done_all_sym,
                color(ColorRole::SECONDARY_CONTAINER),
                color(ColorRole::ON_SECONDARY_CONTAINER),
            ),
            DeliveryState::Sent => (
                "Sent",
                done_sym,
                color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                color(ColorRole::ON_SURFACE_VARIANT),
            ),
            DeliveryState::Sending => (
                "Sending",
                Symbol::named("schedule").unwrap_or(done_sym),
                color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                color(ColorRole::ON_SURFACE_VARIANT),
            ),
        };
        let mut meta_parts = vec![format!("Sent {}", format_short_time(receipts.sent_at_sec))];
        if is_edited {
            meta_parts.push("Edited".to_string());
        }
        if is_forwarded {
            meta_parts.push("Forwarded".to_string());
        }
        let meta_line = meta_parts.join(" · ");

        div()
            .id("read-receipts-scroll")
            .flex()
            .flex_col()
            .w_full()
            .max_h(px(452.0))
            .overflow_y_scroll()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .gap(px(12.0))
            // Quoted message summary card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .gap(px(8.0))
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(16.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .line_height(px(18.0))
                            .text_color(color(ColorRole::ON_SURFACE))
                            .child(preview),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(meta_line),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .px(px(8.0))
                                    .py(px(2.5))
                                    .rounded_full()
                                    .bg(status_bg)
                                    .child(
                                        gpui_kit_material::icons::Icon::from(status_sym)
                                            .size(px(13.5))
                                            .color(status_fg),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(status_fg)
                                            .child(status_label),
                                    ),
                            ),
                    ),
            )
            // Read by section
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(done_all_sym)
                                            .size(px(16.0))
                                            .color(color(ColorRole::PRIMARY)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child("Read by"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(format!("{}", receipts.read_by.len())),
                            ),
                    )
                    .child(if receipts.read_by.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .px(px(14.0))
                            .py(px(12.0))
                            .rounded(px(16.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .text_size(px(12.0))
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child("Not read yet")
                            .into_any_element()
                    } else {
                        render_receipt_rows(
                            &receipts.read_by,
                            true,
                            is_group,
                            &roles,
                            "rcpt-read",
                        )
                    }),
            )
            // Delivered to section (when any members haven't read yet)
            .when(!receipts.delivered_to.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            gpui_kit_material::icons::Icon::from(done_all_sym)
                                                .size(px(16.0))
                                                .color(color(ColorRole::ON_SURFACE_VARIANT)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(color(ColorRole::ON_SURFACE))
                                                .child("Delivered to"),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                        .child(format!("{}", receipts.delivered_to.len())),
                                ),
                        )
                        .child(render_receipt_rows(
                            &receipts.delivered_to,
                            false,
                            is_group,
                            &roles,
                            "rcpt-deliv",
                        )),
                )
            })
            .into_any_element()
    } else {
        div().into_any_element()
    };

    MaterialDialog::new("read-receipts-dialog")
        .modal(is_open)
        .width(440.0)
        .close_button("Close read receipts dialog")
        .icon(gpui_kit_material::icons::Icon::from(done_all_sym))
        .headline("Read by")
        .content(supporting_line(&supporting))
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(24.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .child(body),
        )
        .action(
            MaterialButton::new("read-receipts-done")
                .variant(ButtonVariant::Filled)
                .child("Done")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.read_receipts_dialog_msg = None;
                    cx.notify();
                })),
        )
        .on_dismiss({
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.read_receipts_dialog_msg = None;
                    cx.notify();
                });
            }
        })
        .into_any_element()
}
