//! One view per sidebar page, plus the skill detail view.

mod about;
mod agents;
mod audits;
mod backups;
mod bundles;
mod detail;
mod discover;
mod groups;
mod health;
mod installed;
mod official;
mod overview;
mod preview;
mod topics;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::store::{Page, PreviewOf, Store};

pub fn make(page: Page, store: &Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    let store = store.clone();
    match page {
        Page::Overview => cx.new(|cx| overview::OverviewPage::new(store, cx)).into(),
        Page::Installed => cx
            .new(|cx| installed::InstalledPage::new(store, window, cx))
            .into(),
        Page::Projects => cx
            .new(|cx| groups::GroupsPage::new(groups::Kind::Projects, store, window, cx))
            .into(),
        Page::Plugins => cx
            .new(|cx| groups::GroupsPage::new(groups::Kind::Plugins, store, window, cx))
            .into(),
        Page::Visibility => cx
            .new(|cx| groups::GroupsPage::new(groups::Kind::Visibility, store, window, cx))
            .into(),
        Page::Health => cx.new(|cx| health::HealthPage::new(store, cx)).into(),
        Page::Audits => cx.new(|cx| audits::AuditsPage::new(store, cx)).into(),
        Page::Discover => cx
            .new(|cx| discover::DiscoverPage::new(store, window, cx))
            .into(),
        Page::Official => cx
            .new(|cx| official::OfficialPage::new(store, window, cx))
            .into(),
        Page::Topics => cx.new(|cx| topics::TopicsPage::new(store, cx)).into(),
        Page::Agents => cx
            .new(|cx| agents::AgentsPage::new(store, window, cx))
            .into(),
        Page::Groups => cx.new(|cx| bundles::BundlesPage::new(store, cx)).into(),
        Page::Backups => cx.new(|cx| backups::BackupsPage::new(store, cx)).into(),
        Page::About => cx.new(|cx| about::AboutPage::new(store, cx)).into(),
    }
}

pub fn detail(
    key: String,
    back: &'static str,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let store = store.clone();
    cx.new(|cx| detail::DetailPage::new(key, back, store, window, cx))
        .into()
}

pub fn preview(of: PreviewOf, back: &'static str, store: &Entity<Store>, cx: &mut App) -> AnyView {
    let store = store.clone();
    cx.new(|cx| preview::PreviewPage::new(of, back, store, cx))
        .into()
}

/// Re-renders `V` when the store changes.
fn observe<V: 'static>(store: &Entity<Store>, cx: &mut Context<V>) -> Subscription {
    cx.observe(store, |_, _, cx| cx.notify())
}

/// Runs `work` in the background with the shared state, then `done` on the
/// view. Dropping the returned task drops the result, so a reply to a
/// request the user has moved on from is never shown.
fn load<V, T, F, Fut>(
    store: &Entity<Store>,
    cx: &mut Context<V>,
    work: F,
    done: impl FnOnce(&mut V, Result<T, String>, &mut Context<V>) + 'static,
) -> Task<()>
where
    V: 'static,
    T: Send + 'static,
    F: FnOnce(std::sync::Arc<crate::data::state::AppState>) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>> + Send + 'static,
{
    let task = crate::runtime::run(work(store.read(cx).state.clone()));
    cx.spawn(async move |this, cx| {
        let result = task.await;
        this.update(cx, |this, cx| {
            done(this, result, cx);
            cx.notify();
        })
        .ok();
    })
}

/// Columns of a card grid for the window's width.
fn grid_columns(window: &Window) -> u16 {
    let width = f32::from(window.viewport_size().width) - 220. - 2. * crate::ui::theme::PAD;
    (width / 280.).floor().clamp(1., 4.) as u16
}
