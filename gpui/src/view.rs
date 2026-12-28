//! Draws the Store.

use cosmic::widget::icon;
use cosmic_gpui::{
    Button, ButtonKind, CosmicTheme, body, caption, card, divider, header_bar, heading,
    icon_button, lookup_icon, progress_bar, radius, resize_edges, rgba, spinner, switch, title3,
    title4, window_frame,
};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, NavigationDirection, ObjectFit, ParentElement, Render,
    SharedString, Stateful, Window, div, img, prelude::*, px, svg,
};

use crate::app::{Dialog, ExitCode, Panel, Selected, Store};
use crate::app_info::{AppInfo, AppProvide, AppUrl};
use crate::backend::{BackendName, Package};
use crate::catalog::format_downloads;
use crate::config::AppTheme;
use crate::explore::ExplorePage;
use crate::fl;
use crate::nav::NavPage;
use crate::results::{MAX_RESULTS, SearchResult};

const SIDEBAR: f32 = 200.0;
const PANEL: f32 = 360.0;
const PAD: f32 = 16.0;
const GAP: f32 = 8.0;
/// Width a card needs for its icon and text.
const CARD_MIN: f32 = 320.0;

/// A call on the store, for use in an element's event handler.
fn on<E>(
    store: &Entity<Store>,
    call: impl Fn(&mut Store, &mut Context<Store>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let store = store.clone();
    move |_, _, cx| store.update(cx, |store, cx| call(store, cx))
}

fn app_icon(handle: Option<&icon::Handle>, size: f32) -> AnyElement {
    let path = match handle {
        Some(icon::Handle::Path(path)) => Some(path.clone()),
        Some(icon::Handle::Name(name)) => lookup_icon(name),
        None => None,
    };
    match path {
        Some(path) => img(path)
            .size(px(size))
            .flex_none()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => div().size(px(size)).flex_none().into_any_element(),
    }
}

fn nav_icon(page: NavPage) -> &'static str {
    match page {
        NavPage::Explore => "icons/store-home-symbolic.svg",
        NavPage::Create => "icons/store-create-symbolic.svg",
        NavPage::Work => "icons/store-work-symbolic.svg",
        NavPage::Develop => "icons/store-develop-symbolic.svg",
        NavPage::Learn => "icons/store-learn-symbolic.svg",
        NavPage::Game => "icons/store-game-symbolic.svg",
        NavPage::Relax => "icons/store-relax-symbolic.svg",
        NavPage::Socialize => "icons/store-socialize-symbolic.svg",
        NavPage::Utilities => "icons/store-utilities-symbolic.svg",
        NavPage::Applets => "icons/store-applets-symbolic.svg",
        NavPage::Constellations => "icons/store-constellations-symbolic.svg",
        NavPage::Installed => "icons/store-installed-symbolic.svg",
        NavPage::Updates => "icons/store-updates-symbolic.svg",
    }
}

fn column() -> Div {
    div().flex().flex_col().gap(px(GAP))
}

fn row() -> Div {
    div().flex().items_center().gap(px(GAP))
}

fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    store: &Entity<Store>,
    call: impl Fn(&mut Store, &mut Context<Store>) + 'static,
) -> Button {
    Button::new(id, label).kind(kind).on_click(on(store, call))
}

/// A button that starts another app, which needs the window the click was in.
fn launch_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    store: &Entity<Store>,
    desktop_id: String,
) -> Button {
    let store = store.clone();
    Button::new(id, label)
        .kind(kind)
        .on_click(move |_, window, cx| {
            store.update(cx, |store, cx| store.launch(desktop_id.clone(), window, cx))
        })
}

/// Keeps a press on a card's button from also opening the card.
fn controls(children: Vec<AnyElement>) -> Div {
    row()
        .min_h(px(30.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(children)
}

/// A clickable card for one app.
fn app_card(
    id: impl Into<ElementId>,
    handle: Option<&icon::Handle>,
    info: &AppInfo,
    buttons: Option<Vec<AnyElement>>,
    width: f32,
    cx: &App,
) -> Stateful<Div> {
    let theme = CosmicTheme::get(cx);
    let hover = rgba(theme.text_button.hover);
    let mut text = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(heading(info.name.clone()).truncate())
        .child(body(info.summary.clone()).truncate());
    text = match buttons {
        Some(buttons) => text.child(
            controls(buttons)
                .mt(px(4.0))
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        ),
        None => {
            let mut tags = row().h(px(18.0));
            if info.monthly_downloads > 0 {
                tags = tags.child(caption(format!(
                    "↓ {}",
                    format_downloads(info.monthly_downloads)
                )));
            }
            if !info.developer_name.is_empty() {
                tags = tags.child(caption(info.developer_name.clone()).min_w_0().truncate());
            }
            text.child(tags)
        }
    };
    card(cx)
        .id(id)
        .tab_index(0)
        .w(px(width))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .p(px(GAP))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(app_icon(handle, 64.0))
        .child(text)
}

/// Lays cards out in as many equal columns as fit.
fn card_width(available: f32) -> f32 {
    let columns = ((available + GAP) / (CARD_MIN + GAP)).floor().max(1.0);
    ((available - (columns - 1.0) * GAP) / columns).floor()
}

fn columns(available: f32) -> usize {
    ((available + GAP) / (CARD_MIN + GAP)).floor().max(1.0) as usize
}

fn grid(cards: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex().flex_wrap().gap(px(GAP)).children(cards)
}

fn result_grid(
    prefix: &'static str,
    results: &[SearchResult],
    limit: usize,
    width: f32,
    store: &Entity<Store>,
    cx: &App,
) -> Div {
    grid(results.iter().take(limit).enumerate().map(|(i, result)| {
        let opened = result.clone();
        app_card(
            (prefix, i),
            result.icon_opt.as_ref(),
            &result.info,
            None,
            card_width(width),
            cx,
        )
        .on_click(on(store, move |s, cx| s.open(&opened, cx)))
        .into_any_element()
    }))
}

fn loading(text: String, cx: &App) -> Div {
    let color = rgba(CosmicTheme::get(cx).accent_color());
    column()
        .items_center()
        .justify_center()
        .py(px(64.0))
        .child(spinner("loading", color))
        .child(body(text))
}

fn waiting(
    store: &Store,
    backend: BackendName,
    source_id: &str,
    package: &crate::app_id::AppId,
) -> bool {
    store
        .waiting_installed
        .iter()
        .chain(&store.waiting_updates)
        .any(|(b, s, p)| *b == backend && s == source_id && p == package)
}

fn progress_of(
    store: &Store,
    backend: BackendName,
    source_id: &str,
    package: &crate::app_id::AppId,
) -> Option<f32> {
    store
        .pending
        .values()
        .find(|(op, _)| {
            op.backend_name == backend
                && op.infos.iter().any(|info| info.source_id == source_id)
                && op.package_ids.contains(package)
        })
        .map(|(_, progress)| *progress)
}

/// The buttons that install, open, update or remove one app.
#[allow(clippy::too_many_arguments)]
fn app_buttons(
    s: &Store,
    store: &Entity<Store>,
    prefix: &str,
    backend: BackendName,
    id: &crate::app_id::AppId,
    info: &std::sync::Arc<AppInfo>,
    addon: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let key = |what: &str| SharedString::from(format!("{prefix}-{what}"));
    if let Some(progress) = progress_of(s, backend, &info.source_id, id) {
        return vec![
            div()
                .w(px(200.0))
                .child(progress_bar(progress, cx))
                .into_any_element(),
        ];
    }
    if waiting(s, backend, &info.source_id, id) {
        return Vec::new();
    }
    let Some(package) = s.installed_package(backend, id, info) else {
        let (id, info) = (id.clone(), info.clone());
        let kind = if addon {
            ButtonKind::Standard
        } else {
            ButtonKind::Suggested
        };
        return vec![
            button(key("install"), fl!("install"), kind, store, move |s, cx| {
                s.install(backend, id.clone(), info.clone(), cx)
            })
            .into_any_element(),
        ];
    };
    let mut buttons = Vec::new();
    let is_theme = info
        .provides
        .contains(&AppProvide::Id("com.system76.CosmicThemeBundle".into()));
    if is_theme {
        if s.active_bundle.as_deref() != Some(package.id.raw()) {
            let id = id.clone();
            buttons.push(
                button(
                    key("apply"),
                    fl!("apply"),
                    ButtonKind::Suggested,
                    store,
                    move |s, cx| s.apply_bundle(id.clone(), cx),
                )
                .into_any_element(),
            );
        }
        buttons.push(
            launch_button(
                key("settings"),
                fl!("show-in-settings"),
                ButtonKind::Standard,
                store,
                "com.system76.CosmicSettings.Appearance.desktop".into(),
            )
            .into_any_element(),
        );
    }
    if let Some(desktop_id) = info.desktop_ids.first() {
        if info
            .provides
            .contains(&AppProvide::Id("com.system76.CosmicApplet".into()))
        {
            let id = id.clone();
            buttons.push(
                button(
                    key("place"),
                    fl!("place-on-desktop"),
                    ButtonKind::Suggested,
                    store,
                    move |s, cx| s.show_dialog(Dialog::Place(id.clone()), cx),
                )
                .into_any_element(),
            );
        } else {
            buttons.push(
                launch_button(
                    key("open"),
                    fl!("open"),
                    ButtonKind::Suggested,
                    store,
                    desktop_id.clone(),
                )
                .into_any_element(),
            );
        }
    }
    let update = s
        .updates
        .iter()
        .flatten()
        .find(|(b, p)| *b == backend && p.info.source_id == info.source_id && &p.id == id);
    if let Some((_, package)) = update {
        let (id, info) = (package.id.clone(), package.info.clone());
        buttons.push(
            button(
                key("update"),
                fl!("update"),
                ButtonKind::Standard,
                store,
                move |s, cx| s.update_package(backend, id.clone(), info.clone(), cx),
            )
            .into_any_element(),
        );
    }
    if !id.is_system() {
        let (id, info) = (id.clone(), info.clone());
        buttons.push(
            button(
                key("uninstall"),
                fl!("uninstall"),
                ButtonKind::Standard,
                store,
                move |s, cx| {
                    s.show_dialog(Dialog::Uninstall(backend, id.clone(), info.clone()), cx)
                },
            )
            .into_any_element(),
        );
    }
    buttons
}

fn license_lines(license: &str) -> Vec<AnyElement> {
    let Ok(expr) = spdx::Expression::parse_mode(license, spdx::ParseMode::LAX) else {
        return vec![body(license.to_string()).into_any_element()];
    };
    expr.requirements()
        .enumerate()
        .map(|(i, item)| match &item.req.license {
            spdx::LicenseItem::Spdx { id, .. } => body(id.full_name).into_any_element(),
            spdx::LicenseItem::Other { lic_ref, .. } => match lic_ref.split_once('=') {
                Some((_, url)) => link(("license", i), fl!("proprietary"), url.to_string()),
                None => body(fl!("proprietary")).into_any_element(),
            },
        })
        .collect()
}

/// Text that opens `url` in the browser.
fn link(id: impl Into<ElementId>, label: String, url: String) -> AnyElement {
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .underline()
        .child(label)
        .on_click(move |_, _, _| {
            // Only web and mail links: the address comes from the catalogue.
            let safe = url.starts_with("https://")
                || url.starts_with("http://")
                || url.starts_with("mailto:");
            if !safe {
                log::warn!("not opening {url:?}");
            } else if let Err(err) = open::that_detached(&url) {
                log::warn!("failed to open {url:?}: {err}");
            }
        })
        .into_any_element()
}

fn date(timestamp: i64, format: &str) -> Option<String> {
    let utc = chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0)?;
    Some(utc.with_timezone(&chrono::Local).format(format).to_string())
}

fn app_page(s: &Store, store: &Entity<Store>, selected: &Selected, width: f32, cx: &App) -> Div {
    let info = &selected.info;
    let mut page = column().gap(px(PAD));
    page = page.child(
        row()
            .gap(px(PAD))
            .child(app_icon(selected.icon.as_ref(), 128.0))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(title3(info.name.clone()))
                    .child(body(info.summary.clone()))
                    .child(row().flex_wrap().children(app_buttons(
                        s,
                        store,
                        "app",
                        selected.backend_name,
                        &selected.id,
                        info,
                        false,
                        cx,
                    ))),
            ),
    );

    let current = selected.sources.iter().position(|source| {
        source.backend_name == selected.backend_name && source.source_id == info.source_id
    });
    let sources =
        row()
            .flex_wrap()
            .justify_center()
            .children(selected.sources.iter().enumerate().map(|(i, source)| {
                if selected.sources.len() == 1 {
                    body(source.label.clone()).into_any_element()
                } else {
                    button(
                        ("source", i),
                        source.label.clone(),
                        ButtonKind::Standard,
                        store,
                        move |s, cx| s.open_source(i, cx),
                    )
                    .selected(current == Some(i))
                    .into_any_element()
                }
            }));
    let developer = if info.developer_name.is_empty() {
        fl!("app-developers", app = info.name.as_str())
    } else {
        info.developer_name.clone()
    };
    let fact = |top: String, bottom: String| {
        column()
            .flex_1()
            .items_center()
            .gap(px(2.0))
            .child(heading(top))
            .child(body(bottom))
    };
    let mut facts = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(PAD))
        .child(div().flex_1().child(sources))
        .child(fact(developer, fl!("developer")));
    if info.monthly_downloads > 0 {
        facts = facts.child(fact(
            info.monthly_downloads.to_string(),
            fl!("monthly-downloads"),
        ));
    }
    page = page.child(divider(cx)).child(facts).child(divider(cx));

    if let Some(screenshot) = info.screenshots.get(selected.shown) {
        let several = info.screenshots.len() > 1;
        let arrow = |id: &'static str, name: &str, fallback, step: isize| {
            icon_button(id, name, fallback, cx)
                .on_click(on(store, move |s, cx| s.show_screenshot(step, cx)))
        };
        let image = match selected.screenshots.get(&selected.shown) {
            Some(image) => div()
                .id("screenshot")
                .h(px(320.0))
                .w_full()
                .cursor_pointer()
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .on_click(on(store, |s, cx| s.set_gallery(true, cx)))
                .into_any_element(),
            None => loading(fl!("loading"), cx).h(px(320.0)).into_any_element(),
        };
        page = page.child(
            row()
                .when(several, |r| {
                    r.child(arrow("previous-shot", "go-previous-symbolic", "‹", -1))
                })
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .child(image)
                        .child(caption(screenshot.caption.clone())),
                )
                .when(several, |r| {
                    r.child(arrow("next-shot", "go-next-symbolic", "›", 1))
                }),
        );
    }
    page = page.child(body(info.description.clone()));

    if !selected.addons.is_empty() {
        let shown = if selected.all_addons {
            selected.addons.len()
        } else {
            4
        };
        let mut list = card(cx).flex().flex_col().p(px(GAP)).gap(px(GAP));
        for (i, (id, info)) in selected.addons.iter().take(shown).enumerate() {
            list = list.child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(body(info.name.clone()))
                            .child(caption(info.summary.clone()).truncate()),
                    )
                    .child(row().children(app_buttons(
                        s,
                        store,
                        &format!("addon{i}"),
                        selected.backend_name,
                        id,
                        info,
                        true,
                        cx,
                    ))),
            );
        }
        if selected.addons.len() > shown {
            list = list.child(button(
                "view-more",
                fl!("view-more"),
                ButtonKind::Text,
                store,
                |s, cx| {
                    if let Some(selected) = &mut s.selected {
                        selected.all_addons = true;
                        cx.notify();
                    }
                },
            ));
        }
        page = page.child(column().child(title4(fl!("addons"))).child(list));
    }

    if let Some(release) = info.releases.first() {
        let mut notes = column().child(title4(fl!("version", version = release.version.as_str())));
        if let Some(when) = release.timestamp.and_then(|t| date(t, "%b %-d, %-Y")) {
            notes = notes.child(body(when));
        }
        if let Some(description) = &release.description {
            notes = notes.child(body(description.clone()));
        }
        page = page.child(notes);
    }

    if let Some(license) = &info.license_opt {
        page = page.child(
            column()
                .child(title4(fl!("licenses")))
                .children(license_lines(license)),
        );
    }

    if !info.urls.is_empty() {
        let links = info.urls.iter().enumerate().map(|(i, url)| {
            let (name, url) = match url {
                AppUrl::BugTracker(url) => (fl!("bug-tracker"), url),
                AppUrl::Contact(url) => (fl!("contact"), url),
                AppUrl::Donation(url) => (fl!("donation"), url),
                AppUrl::Faq(url) => (fl!("faq"), url),
                AppUrl::Help(url) => (fl!("help"), url),
                AppUrl::Homepage(url) => (fl!("homepage"), url),
                AppUrl::Translate(url) => (fl!("translate"), url),
            };
            link(("url", i), name, url.clone())
        });
        let links = if width < 416.0 { column() } else { row() }.children(links);
        page = page.child(links);
    }
    page
}

fn explore(s: &Store, store: &Entity<Store>, width: f32, cx: &App) -> Div {
    if let Some(page) = s.explore_page {
        let content = column().child(title3(page.title()));
        return match s.explore_results.get(&page) {
            Some(results) => content.child(result_grid(
                "explore",
                results,
                MAX_RESULTS,
                width,
                store,
                cx,
            )),
            None => content.child(loading(fl!("loading"), cx)),
        };
    }
    if s.explore_results.is_empty() {
        return loading(fl!("loading"), cx);
    }
    let columns = columns(width);
    let limit = match columns {
        1 => 4,
        2 => 8,
        3 => 9,
        n => n * 2,
    };
    let mut content = column().gap(px(32.0));
    for (i, page) in ExplorePage::all().iter().copied().enumerate() {
        let Some(results) = s.explore_results.get(&page).filter(|r| !r.is_empty()) else {
            continue;
        };
        let title = row()
            .id(("section", i))
            .tab_index(0)
            .cursor_pointer()
            .child(title4(page.title()))
            .child(title4("›"))
            .on_click(on(store, move |s, cx| s.open_explore(Some(page), cx)));
        const PREFIXES: [&str; 14] = [
            "e0", "e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8", "e9", "e10", "e11", "e12", "e13",
        ];
        content = content.child(column().child(title).child(result_grid(
            PREFIXES[i],
            results,
            limit,
            width,
            store,
            cx,
        )));
    }
    content
}

fn installed(s: &Store, store: &Entity<Store>, width: f32, cx: &App) -> Div {
    let content = column().child(title3(NavPage::Installed.title()));
    let Some(results) = &s.installed_results else {
        return content.child(loading(fl!("loading"), cx));
    };
    if results.is_empty() {
        return content.child(body(fl!("no-installed-applications")));
    }
    content.child(grid(results.iter().enumerate().map(|(i, result)| {
        let opened = result.clone();
        let buttons = result
            .info
            .desktop_ids
            .first()
            .map(|desktop_id| {
                let desktop_id = desktop_id.clone();
                vec![
                    launch_button(
                        ("open", i),
                        fl!("open"),
                        ButtonKind::Standard,
                        store,
                        desktop_id,
                    )
                    .into_any_element(),
                ]
            })
            .unwrap_or_default();
        app_card(
            ("installed", i),
            result.icon_opt.as_ref(),
            &result.info,
            Some(buttons),
            card_width(width),
            cx,
        )
        .on_click(on(store, move |s, cx| s.open(&opened, cx)))
        .into_any_element()
    })))
}

fn update_card(
    s: &Store,
    store: &Entity<Store>,
    index: usize,
    backend: BackendName,
    package: &Package,
    width: f32,
    cx: &App,
) -> AnyElement {
    let source = &package.info.source_id;
    let buttons = if let Some(progress) = progress_of(s, backend, source, &package.id) {
        vec![
            div()
                .w(px(160.0))
                .child(progress_bar(progress, cx))
                .into_any_element(),
        ]
    } else if waiting(s, backend, source, &package.id) {
        Vec::new()
    } else {
        let (id, info) = (package.id.clone(), package.info.clone());
        vec![
            button(
                ("update", index),
                fl!("update"),
                ButtonKind::Standard,
                store,
                move |s, cx| s.update_package(backend, id.clone(), info.clone(), cx),
            )
            .into_any_element(),
            icon_button(("notes", index), "help-info-symbolic", "i", cx)
                .on_click(on(store, move |s, cx| {
                    s.toggle_panel(Panel::ReleaseNotes(index), cx)
                }))
                .into_any_element(),
        ]
    };
    let opened = package.clone();
    app_card(
        ("updates", index),
        Some(&package.icon),
        &package.info,
        Some(buttons),
        card_width(width),
        cx,
    )
    .on_click(on(store, move |s, cx| s.open_package(backend, &opened, cx)))
    .into_any_element()
}

fn updates(s: &Store, store: &Entity<Store>, width: f32, cx: &App) -> Div {
    let mut header = row().child(title3(NavPage::Updates.title()).flex_1());
    let Some(updates) = &s.updates else {
        return column()
            .child(header)
            .child(loading(fl!("checking-for-updates"), cx));
    };
    let check = button(
        "check",
        fl!("check-for-updates"),
        ButtonKind::Standard,
        store,
        |s, cx| s.check_for_updates(cx),
    );
    if updates.is_empty() {
        return column().child(header).child(
            column()
                .items_center()
                .py(px(48.0))
                .child(body(fl!("no-updates")))
                .child(check),
        );
    }
    header = header.child(check).child(button(
        "update-all",
        fl!("update-all"),
        ButtonKind::Standard,
        store,
        |s, cx| s.update_all(cx),
    ));
    column()
        .child(header)
        .child(grid(updates.iter().enumerate().map(
            |(i, (backend, package))| update_card(s, store, i, *backend, package, width, cx),
        )))
}

fn category(s: &Store, store: &Entity<Store>, width: f32, cx: &App) -> Div {
    let page = s.page;
    let mut content = column().child(title3(page.title()));
    let Some((_, results)) = s.category_results.as_ref().filter(|(p, _)| *p == page) else {
        return content.child(loading(fl!("loading"), cx));
    };
    if page == NavPage::Applets
        && s.repositories()
            .iter()
            .any(|r| r.data.is_some() && !r.enabled)
    {
        content = content.child(
            column()
                .items_center()
                .py(px(PAD))
                .child(body(fl!("enable-flathub-cosmic")))
                .child(button(
                    "manage",
                    fl!("manage-repositories"),
                    ButtonKind::Standard,
                    store,
                    |s, cx| s.toggle_panel(Panel::Repositories, cx),
                )),
        );
    }
    content.child(result_grid(
        "category",
        results,
        MAX_RESULTS,
        width,
        store,
        cx,
    ))
}

fn page(s: &Store, store: &Entity<Store>, width: f32, cx: &App) -> Div {
    if let Some(selected) = &s.selected {
        return app_page(s, store, selected, width, cx);
    }
    if let Some((input, results)) = &s.search_results {
        if results.is_empty() {
            return column().child(body(fl!("no-results", search = input.as_str())));
        }
        return result_grid("search", results, MAX_RESULTS, width, store, cx);
    }
    match s.page {
        NavPage::Explore => explore(s, store, width, cx),
        NavPage::Installed => installed(s, store, width, cx),
        NavPage::Updates => updates(s, store, width, cx),
        _ => category(s, store, width, cx),
    }
}

fn settings(s: &Store, store: &Entity<Store>) -> Div {
    let themes = [
        (AppTheme::System, fl!("match-desktop")),
        (AppTheme::Dark, fl!("dark")),
        (AppTheme::Light, fl!("light")),
    ];
    column()
        .child(heading(fl!("appearance")))
        .child(body(fl!("theme")))
        .child(
            row()
                .flex_wrap()
                .children(themes.into_iter().enumerate().map(|(i, (theme, label))| {
                    button(
                        ("theme", i),
                        label,
                        ButtonKind::Standard,
                        store,
                        move |s, cx| s.set_theme(theme, cx),
                    )
                    .selected(s.config.app_theme == theme)
                })),
        )
}

fn operations(s: &Store, cx: &App) -> Div {
    let mut content = column().gap(px(PAD));
    if !s.pending.is_empty() {
        content = content.child(column().child(heading(fl!("pending"))).children(
            s.pending.values().rev().map(|(op, progress)| {
                column()
                    .gap(px(4.0))
                    .child(progress_bar(*progress, cx))
                    .child(body(op.pending_text((progress * 100.0) as i32)))
            }),
        ));
    }
    if !s.failed.is_empty() {
        content = content.child(column().child(heading(fl!("failed"))).children(
            s.failed.values().rev().map(|(op, progress, error)| {
                column()
                    .gap(px(2.0))
                    .child(body(op.pending_text((progress * 100.0) as i32)))
                    .child(caption(error.clone()))
            }),
        ));
    }
    if !s.complete.is_empty() {
        content = content.child(
            column().child(heading(fl!("complete"))).children(
                s.complete
                    .values()
                    .rev()
                    .map(|op| body(op.completed_text())),
            ),
        );
    }
    if s.pending.is_empty() && s.failed.is_empty() && s.complete.is_empty() {
        content = content.child(body(fl!("no-operations")));
    }
    content
}

fn repositories(s: &Store, store: &Entity<Store>, cx: &App) -> Div {
    if !cfg!(feature = "flatpak") {
        return column().child(body(fl!("no-flatpak")));
    }
    let all = s.repositories();
    let idle = s.repos_changing.is_empty();
    let mut recommended = card(cx).flex().flex_col().p(px(GAP)).gap(px(GAP));
    let mut custom = card(cx).flex().flex_col().p(px(GAP)).gap(px(GAP));
    let mut has_custom = false;
    for (i, repository) in all.iter().enumerate() {
        let backend = repository.backend_name;
        // Adding one adds what it needs; removing one removes what needs it.
        let mut adds = Vec::new();
        let mut removes = Vec::new();
        let related = all.iter().filter(|o| o.backend_name == backend);
        for other in related {
            let is_self = other.id == repository.id;
            if let Some(data) = other.data
                && !other.enabled
                && (is_self || repository.requires.contains(&other.id.as_str()))
            {
                adds.push(crate::operation::RepositoryAdd {
                    id: other.id.clone(),
                    data: data.to_vec(),
                });
            }
            if other.enabled && (is_self || other.requires.contains(&repository.id.as_str())) {
                removes.push(crate::operation::RepositoryRemove {
                    id: other.id.clone(),
                    name: other.name.clone(),
                });
            }
        }
        let changing = s
            .repos_changing
            .iter()
            .find(|x| x.0 == backend && x.1 == repository.id);
        let control = match changing {
            Some((_, _, adding)) => body(if *adding {
                fl!("adding")
            } else {
                fl!("removing")
            })
            .into_any_element(),
            None if !repository.enabled => button(
                ("add", i),
                fl!("add"),
                ButtonKind::Text,
                store,
                move |s, cx| s.add_repositories(backend, adds.clone(), cx),
            )
            .disabled(!idle)
            .into_any_element(),
            None => button(
                ("remove", i),
                fl!("remove"),
                ButtonKind::Text,
                store,
                move |s, cx| s.remove_repositories(backend, removes.clone(), false, cx),
            )
            .disabled(!idle)
            .into_any_element(),
        };
        let item = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(body(repository.name.clone()))
                    .child(caption(repository.id.clone()).truncate()),
            )
            .child(control);
        if repository.data.is_some() {
            recommended = recommended.child(item);
        } else {
            has_custom = true;
            custom = custom.child(item);
        }
    }
    if !has_custom {
        custom = custom.child(body(fl!("no-custom-flatpak-sources")));
    }
    column()
        .child(heading(fl!("recommended-flatpak-sources")))
        .child(recommended)
        .child(heading(fl!("custom-flatpak-sources")))
        .child(caption(fl!("import-flatpakrepo")))
        .child(custom)
        .child(
            row().justify_end().child(
                button(
                    "import",
                    fl!("import"),
                    ButtonKind::Standard,
                    store,
                    |s, cx| s.import_repository(cx),
                )
                .disabled(!idle),
            ),
        )
}

fn release_notes(s: &Store, index: usize) -> (String, Div) {
    let Some((_, package)) = s.updates.as_ref().and_then(|u| u.get(index)) else {
        return (String::new(), column());
    };
    let name = package.info.name.clone();
    if package.id.is_system() {
        let refs = if package.info.pkgnames.is_empty() {
            &package.info.flatpak_refs
        } else {
            &package.info.pkgnames
        };
        let version = |name: &str, what: &str| package.extra.get(&format!("{name}_{what}"));
        let lines = refs.iter().map(|name| {
            body(
                match (version(name, "installed"), version(name, "update")) {
                    (Some(old), Some(new)) => format!("{name}: {old} → {new}"),
                    (Some(old), None) => format!("{name}: {old}"),
                    (None, Some(new)) => format!("{name}: → {new}"),
                    (None, None) => name.to_string(),
                },
            )
        });
        let content = column()
            .child(title4(fl!("system-package-updates")))
            .children(lines);
        return (name, content);
    }
    // Releases are listed newest first.
    let release = package.info.releases.first();
    let mut content = column().child(title4(format!(
        "{} {}",
        fl!("latest-version"),
        release.map_or("", |r| r.version.as_str())
    )));
    if let Some(when) = release
        .and_then(|r| r.timestamp)
        .and_then(|t| date(t, "%Y-%m-%d"))
    {
        content = content.child(body(when));
    }
    content = content.child(body(
        release
            .and_then(|r| r.description.clone())
            .unwrap_or_else(|| fl!("no-description")),
    ));
    if let Some(url) = release.and_then(|r| r.url.clone()) {
        content = content.child(caption(url));
    }
    (name, content)
}

fn panel(s: &Store, store: &Entity<Store>, which: &Panel, cx: &App) -> Div {
    let (title, content) = match which {
        Panel::Operations => (fl!("operations"), operations(s, cx)),
        Panel::Settings => (fl!("settings"), settings(s, store)),
        Panel::Repositories => (fl!("software-repositories"), repositories(s, store, cx)),
        Panel::ReleaseNotes(index) => release_notes(s, *index),
    };
    let which = which.clone();
    column()
        .w(px(PANEL))
        .flex_none()
        .min_h_0()
        .p(px(PAD))
        .border_l_1()
        .border_color(rgba(CosmicTheme::get(cx).background(false).divider))
        .child(
            row().child(title4(title).flex_1().min_w_0()).child(
                icon_button("close-panel", "window-close-symbolic", "×", cx)
                    .on_click(on(store, move |s, cx| s.toggle_panel(which.clone(), cx))),
            ),
        )
        .child(
            div()
                .id("panel-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(content),
        )
}

/// A box in the middle of the window, over everything else.
fn modal(content: impl IntoElement, cx: &App) -> Div {
    let background = CosmicTheme::get(cx).background(false);
    let mut scrim = rgba(background.base);
    scrim.a = 0.8;
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(scrim)
        .occlude()
        .child(
            card(cx)
                .bg(rgba(background.base))
                .border_1()
                .border_color(rgba(background.divider))
                .w(px(480.0))
                .max_w_full()
                .max_h_full()
                .p(px(24.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(content),
        )
}

fn dialog(s: &Store, store: &Entity<Store>, dialog: &Dialog, cx: &App) -> Div {
    let cancel = || {
        button(
            "cancel",
            fl!("cancel"),
            ButtonKind::Standard,
            store,
            |s, cx| s.cancel_dialog(cx),
        )
    };
    let confirm =
        |label: String, kind| button("confirm", label, kind, store, |s, cx| s.confirm_dialog(cx));
    let buttons = |children: Vec<Button>| row().justify_end().children(children);
    let content = match dialog {
        Dialog::FailedOperation(id) => {
            let (title, text) = s
                .failed
                .get(id)
                .map(|(op, _, err)| op.failed_dialog(err))
                .unwrap_or_default();
            column()
                .child(title4(title))
                .child(
                    div()
                        .id("error")
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .child(body(text)),
                )
                .child(buttons(vec![cancel()]))
        }
        Dialog::RepositoryAddError(err) => column()
            .child(title4(fl!("repository-add-error-title")))
            .child(body(err.clone()))
            .child(buttons(vec![cancel()])),
        Dialog::RepositoryRemove(_, error) => {
            let name = error.rms.first().map_or("", |rm| rm.name.as_str());
            let dependency = error.rms.get(1).map_or("none", |rm| rm.name.as_str());
            column()
                .child(title4(fl!("repository-remove-title", name = name)))
                .child(body(fl!("repository-remove-body", dependency = dependency)))
                .child(
                    div()
                        .id("installed-from-repository")
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .children(error.installed.iter().map(|(_, name)| body(name.clone()))),
                )
                .child(buttons(vec![
                    cancel(),
                    confirm(fl!("remove"), ButtonKind::Destructive),
                ]))
        }
        Dialog::Uninstall(backend, _, info) => {
            let name = info.name.as_str();
            let mut content = column()
                .child(title4(fl!("uninstall-app", name = name)))
                .child(body(if backend.is_flatpak() {
                    fl!("uninstall-app-flatpak-warning", name = name)
                } else {
                    fl!("uninstall-app-warning", name = name)
                }));
            // Only Flatpak keeps an app's data apart, to be deleted with it.
            if backend.is_flatpak() {
                content = content.child(
                    row()
                        .child(switch("purge", s.purge_data, cx).tab_index(0).on_click(on(
                            store,
                            |s, cx| {
                                s.purge_data = !s.purge_data;
                                cx.notify();
                            },
                        )))
                        .child(body(fl!("delete-app-data"))),
                );
            }
            content.child(buttons(vec![
                cancel(),
                confirm(fl!("uninstall"), ButtonKind::Destructive),
            ]))
        }
        Dialog::Place(_) => {
            let choice = |id: &'static str, label: String, dock: bool| {
                button(id, label, ButtonKind::Standard, store, move |s, cx| {
                    s.place_in_dock = dock;
                    cx.notify();
                })
                .selected(s.place_in_dock == dock)
            };
            column()
                .child(title4(fl!("place-applet")))
                .child(body(fl!("place-applet-desc")))
                .child(
                    row()
                        .child(choice("panel", fl!("panel"), false))
                        .child(choice("dock", fl!("dock"), true)),
                )
                .child(buttons(vec![
                    cancel(),
                    confirm(fl!("place-and-refine"), ButtonKind::Suggested),
                ]))
        }
    };
    modal(content, cx)
}

fn gallery(store: &Entity<Store>, selected: &Selected, cx: &App) -> Option<Div> {
    let screenshot = selected.info.screenshots.get(selected.shown)?;
    let background = CosmicTheme::get(cx).background(false);
    let mut scrim = rgba(background.base);
    scrim.a = 0.95;
    let several = selected.info.screenshots.len() > 1;
    let arrow = |id: &'static str, name: &str, fallback, step: isize| {
        icon_button(id, name, fallback, cx)
            .on_click(on(store, move |s, cx| s.show_screenshot(step, cx)))
    };
    let image = match selected.screenshots.get(&selected.shown) {
        Some(image) => img(image.clone())
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => loading(fl!("loading"), cx).into_any_element(),
    };
    Some(
        column()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .p(px(PAD))
            .bg(scrim)
            .occlude()
            .child(
                row()
                    .justify_center()
                    .child(heading(screenshot.caption.clone()).flex_1())
                    .child(
                        icon_button("close-gallery", "window-close-symbolic", "×", cx)
                            .on_click(on(store, |s, cx| s.set_gallery(false, cx))),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .when(several, |r| {
                        r.child(arrow("gallery-previous", "go-previous-symbolic", "‹", -1))
                    })
                    .child(div().flex_1().min_w_0().h_full().child(image))
                    .when(several, |r| {
                        r.child(arrow("gallery-next", "go-next-symbolic", "›", 1))
                    }),
            ),
    )
}

fn footer(s: &Store, store: &Entity<Store>, cx: &App) -> Option<Div> {
    if s.in_footer.is_empty() {
        return None;
    }
    let running = s.pending.len();
    let finished = s
        .in_footer
        .iter()
        .filter(|id| s.complete.contains_key(id))
        .count();
    let total: f32 = s.pending.values().map(|(_, p)| *p).sum::<f32>() + finished as f32;
    let fraction = total / (running + finished).max(1) as f32;
    let percent = (fraction * 100.0) as i32;
    let title = match running {
        0 | 1 => s
            .pending
            .values()
            .next()
            .map(|(op, p)| op.pending_text((p * 100.0) as i32))
            .unwrap_or_default(),
        _ if finished > 0 => fl!(
            "operations-running-finished",
            running = running,
            finished = finished,
            percent = percent
        ),
        _ => fl!("operations-running", running = running, percent = percent),
    };
    Some(
        card(cx)
            .m(px(GAP))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(progress_bar(fraction, cx))
            .child(body(title))
            .child(
                row()
                    .justify_between()
                    .child(button(
                        "details",
                        fl!("details"),
                        ButtonKind::Text,
                        store,
                        |s, cx| s.toggle_panel(Panel::Operations, cx),
                    ))
                    .child(button(
                        "dismiss",
                        fl!("dismiss"),
                        ButtonKind::Standard,
                        store,
                        |s, cx| s.dismiss_footer(cx),
                    )),
            ),
    )
}

fn sidebar(s: &Store, store: &Entity<Store>, cx: &App) -> impl IntoElement {
    let theme = CosmicTheme::get(cx);
    let (hover, selected) = (
        rgba(theme.text_button.hover),
        rgba(theme.text_button.selected),
    );
    let (on_color, accent) = (
        rgba(theme.background(false).on),
        rgba(theme.accent_text_color()),
    );
    let corner = radius(theme.radius_xl());
    let items = NavPage::all().iter().enumerate().map(|(i, &page)| {
        let active = page == s.page && s.search_results.is_none();
        let color = if active { accent } else { on_color };
        row()
            .id(("nav", i))
            .tab_index(0)
            .px(px(12.0))
            .py(px(6.0))
            .rounded(corner)
            .cursor_pointer()
            .text_color(color)
            .when(active, |d| d.bg(selected).font_weight(FontWeight::SEMIBOLD))
            .when(!active, |d| d.hover(move |s| s.bg(hover)))
            .child(
                svg()
                    .path(nav_icon(page))
                    .size(px(16.0))
                    .flex_none()
                    .text_color(color),
            )
            .child(page.title())
            .on_click(on(store, move |s, cx| s.navigate(page, cx)))
    });
    div()
        .id("sidebar")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(SIDEBAR))
        .min_h_0()
        .overflow_y_scroll()
        .gap(px(2.0))
        .p(px(GAP))
        .children(items)
}

fn header(s: &Store, store: &Entity<Store>, window: &Window, cx: &App) -> Stateful<Div> {
    let start = if s.search_active {
        row()
            .child(div().w(px(240.0)).child(s.search_input.clone()))
            .child(
                icon_button("clear-search", "window-close-symbolic", "×", cx)
                    .on_click(on(store, |s, cx| s.clear_search(cx))),
            )
            .into_any_element()
    } else {
        let store = store.clone();
        icon_button("search", "system-search-symbolic", "⌕", cx)
            .on_click(move |_, window, cx| {
                store.update(cx, |s, cx| {
                    s.search_active = true;
                    window.focus(
                        &gpui::Focusable::focus_handle(s.search_input.read(cx), cx),
                        cx,
                    );
                    cx.notify();
                })
            })
            .into_any_element()
    };
    let color = rgba(CosmicTheme::get(cx).accent_color());
    let end = row()
        .when(s.busy(), |r| r.child(spinner("busy", color)))
        .child(
            icon_button("repositories", "application-menu-symbolic", "≡", cx)
                .on_click(on(store, |s, cx| s.toggle_panel(Panel::Repositories, cx))),
        )
        .child(
            icon_button("settings", "preferences-system-symbolic", "⚙", cx)
                .on_click(on(store, |s, cx| s.toggle_panel(Panel::Settings, cx))),
        );
    header_bar(fl!("app-name"), start, end, window, cx)
}

impl Store {
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let gallery = self.selected.as_ref().is_some_and(|s| s.gallery);
        let plain = !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform;
        match key.key.as_str() {
            "escape" => {
                self.back(cx);
                window.focus(&self.focus, cx);
            }
            "left" | "up" if gallery => self.show_screenshot(-1, cx),
            "right" | "down" if gallery => self.show_screenshot(1, cx),
            "w" | "q" if key.modifiers.control => window.remove_window(),
            "f" if key.modifiers.control => {
                self.search_active = true;
                let handle = gpui::Focusable::focus_handle(self.search_input.read(cx), cx);
                window.focus(&handle, cx);
                cx.notify();
            }
            "tab" if key.modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            // Typing anywhere starts a search.
            _ if plain && self.focus.is_focused(window) && self.dialogs.is_empty() => {
                if let Some(typed) = key.key_char.as_deref()
                    && typed.chars().all(|c| !c.is_control() && !c.is_whitespace())
                {
                    let text = format!("{}{typed}", self.search_input.read(cx).text());
                    self.search_for(&text, cx);
                    let handle = gpui::Focusable::focus_handle(self.search_input.read(cx), cx);
                    window.focus(&handle, cx);
                }
            }
            _ => {}
        }
    }

    /// The installer that a media player opens for a missing codec.
    fn codec_view(&self, store: &Entity<Self>, window: &mut Window, cx: &App) -> Div {
        let Some(codec) = &self.codec else {
            return div();
        };
        let exit = |id: &'static str, label: String, code: ExitCode| {
            Button::new(id, label).on_click(move |_, _, _| std::process::exit(code as i32))
        };
        let mut content = column()
            .size_full()
            .p(px(24.0))
            .child(title3(fl!("codec-title")))
            .child(body(fl!(
                "codec-header",
                application = codec.codec.application.as_str(),
                description = codec.codec.description.as_str()
            )));
        let mut list = div()
            .id("codecs")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(GAP));
        let mut buttons = row().justify_end();
        if codec.installing {
            list = list.child(operations(self, cx));
            if self.pending.is_empty() {
                let (text, code) = if self.failed.is_empty() {
                    (fl!("codec-installed"), ExitCode::Success)
                } else {
                    (fl!("codec-error"), ExitCode::Error)
                };
                list = list.child(body(text));
                buttons = buttons.child(exit("close", fl!("close"), code));
            }
        } else {
            if !codec.searched {
                list = list.child(loading(fl!("loading"), cx));
            }
            for (i, result) in self
                .search_results
                .iter()
                .flat_map(|(_, results)| results)
                .enumerate()
            {
                let ticked = codec.chosen.contains(&i);
                list = list.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(body(result.info.name.clone()))
                                .child(caption(result.info.summary.clone())),
                        )
                        .child(
                            switch(("codec", i), ticked, cx)
                                .tab_index(0)
                                .on_click(on(store, move |s, cx| s.toggle_codec(i, cx))),
                        ),
                );
            }
            buttons = buttons
                .child(exit("cancel", fl!("cancel"), ExitCode::UserAbort))
                .child(
                    button(
                        "install",
                        fl!("install"),
                        ButtonKind::Suggested,
                        store,
                        |s, cx| s.install_codecs(cx),
                    )
                    .disabled(codec.chosen.is_empty()),
                );
        }
        content = content.child(list);
        if !codec.installing {
            content = content.child(caption(fl!("codec-footer")));
        }
        window_frame(cx)
            .child(header_bar(fl!("codec-title"), div(), div(), window, cx))
            .child(content.child(buttons).flex_1().min_h_0())
            .children(resize_edges(window))
    }
}

impl Render for Store {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = cx.entity();
        if self.codec.is_some() {
            return self.codec_view(&store, window, cx).into_any_element();
        }
        // Keys must still arrive after the button that had focus is gone.
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let viewport = f32::from(window.viewport_size().width);
        let side = if self.panel.is_some() { PANEL } else { 0.0 };
        let width = (viewport - SIDEBAR - side - 2.0 * PAD).clamp(200.0, 1600.0);

        let back = if self.selected.is_some() {
            Some(button(
                "back",
                format!("‹ {}", fl!("back")),
                ButtonKind::Text,
                &store,
                |s, cx| s.close_app(cx),
            ))
        } else if self.explore_page.is_some() && self.search_results.is_none() {
            Some(button(
                "back-to-explore",
                format!("‹ {}", NavPage::Explore.title()),
                ButtonKind::Text,
                &store,
                |s, cx| s.open_explore(None, cx),
            ))
        } else {
            None
        };
        let context = self.scroll_context();
        let content = page(self, &store, width, cx);
        let middle = column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when_some(back, |m, back| m.child(row().px(px(PAD)).child(back)))
            .child(
                div()
                    .id(("page", context))
                    .track_scroll(&self.scroll[context])
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .px(px(PAD))
                            .pb(px(PAD))
                            .w(px(width + 2.0 * PAD))
                            .mx_auto()
                            .child(content),
                    ),
            )
            .children(footer(self, &store, cx));

        let overlay = self
            .selected
            .as_ref()
            .filter(|s| s.gallery)
            .and_then(|selected| gallery(&store, selected, cx))
            .or_else(|| self.dialogs.front().map(|d| dialog(self, &store, d, cx)));

        window_frame(cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.back(cx);
                }),
            )
            .child(header(self, &store, window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar(self, &store, cx))
                    .child(middle)
                    .children(
                        self.panel
                            .as_ref()
                            .map(|which| panel(self, &store, which, cx)),
                    ),
            )
            .children(overlay)
            .children(resize_edges(window))
            .into_any_element()
    }
}
