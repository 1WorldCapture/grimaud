//! 左边的应用栏：切换应用，拖动换位置，拖到一起成组。

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, WindowExt as _,
    button::{Button, ButtonVariants as _},
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{HOME, Panel, Shell, drag_area, form_dialog};
use crate::dock::{Group, Item, Place};
use crate::group_name::{GroupName, Named};
use crate::icon;
use crate::policy::host_of;
use crate::store::Surface;
use crate::theme::app_tile;

/// 刚好放下左上角的三个窗口按钮
pub const DOCK_WIDTH: f32 = 72.;
const ICON: f32 = 40.;

/// 应用或收起的组在应用栏里的样子
#[derive(Clone)]
enum Tile {
    App(String, Option<Arc<Image>>),
    Group(Vec<(String, Option<Arc<Image>>)>),
}

/// 正在拖的应用或组
struct Dragged {
    id: String,
    group: bool,
    tile: Tile,
}

struct Preview {
    tile: Tile,
    offset: Point<Pixels>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 图标跟在光标正中
        let half = px(ICON / 2.);
        div().pl(self.offset.x - half).pt(self.offset.y - half).child(self.tile.view(cx).opacity(0.85))
    }
}

impl Tile {
    fn view(&self, cx: &App) -> Div {
        match self {
            Self::App(name, icon) => app_tile(name, icon.clone(), ICON),
            Self::Group(apps) => div()
                .size(px(ICON))
                .flex_shrink_0()
                .rounded(px(ICON * 0.26))
                .bg(cx.theme().primary.opacity(0.16))
                .p(px(4.))
                .flex()
                .flex_wrap()
                .content_start()
                .gap(px(2.))
                .children(apps.iter().take(4).map(|(name, icon)| app_tile(name, icon.clone(), 15.))),
        }
    }
}

/// 光标在目标的上面、中间还是下面
fn place(target: &str, at: f32, can_join: bool) -> Place {
    let edge = if can_join { 0.25 } else { 0.5 };
    if at < edge {
        Place::Before(target.into())
    } else if can_join && at < 1. - edge {
        Place::Into(target.into())
    } else {
        Place::After(target.into())
    }
}

/// 右键菜单里的一项，对 `id` 这个应用或组做一件事
fn menu_item(
    label: &'static str,
    shell: &WeakEntity<Shell>,
    id: &str,
    run: fn(&mut Shell, &str, &mut Window, &mut Context<Shell>),
) -> PopupMenuItem {
    let (shell, id) = (shell.clone(), id.to_string());
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        shell.update(cx, |shell, cx| run(shell, &id, window, cx)).ok();
    })
}

/// 停在上面时的提示。右键菜单开着时不出来，免得盖住菜单
fn tip(text: impl Into<SharedString>, shell: WeakEntity<Shell>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| {
        // 右键之前就在等着出来的那次，GPUI 不会取消，所以到出来时再看
        if shell.read_with(cx, |shell, _| shell.menu.is_some()).unwrap_or_default() {
            return cx.new(|_| EmptyView).into();
        }
        Tooltip::new(text.clone()).build(window, cx)
    }
}

/// 记住这个菜单正开着
fn track_menu(shell: &WeakEntity<Shell>, cx: &mut Context<PopupMenu>) {
    let menu = cx.entity();
    let on_close = |shell: &mut Shell, _, _: &DismissEvent, _: &mut Context<Shell>| shell.menu = None;
    shell.update(cx, |shell, cx| shell.menu = Some(cx.subscribe(&menu, on_close))).ok();
}

impl Shell {
    pub(super) fn load_icon(&mut self, id: &str) {
        if let Some(png) = self.store.icon(id) {
            self.icons.insert(id.into(), Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        }
    }

    pub(super) fn set_icon(&mut self, id: &str, png: &[u8], cx: &mut Context<Self>) {
        if self.icons.get(id).is_some_and(|icon| icon.bytes == png) {
            return;
        }
        if let Err(error) = self.store.save_icon(id, png) {
            tracing::warn!("没能保存图标：{error:#}");
        }
        let icon = Arc::new(Image::from_bytes(ImageFormat::Png, png.into()));
        if let Some(chat) = self.chats.get(id) {
            chat.update(cx, |chat, cx| chat.set_icon(icon.clone(), cx));
        }
        self.icons.insert(id.into(), icon);
        self.refresh_dashboard(cx);
        cx.notify();
    }

    /// 启动时给还没有图标的网页应用补上，一次取一个。取不到的下次启动再试
    pub(super) fn fetch_missing_icons(&mut self, preloading: &[String], cx: &mut Context<Self>) {
        let apps = self.store.apps().iter().filter(|app| !self.icons.contains_key(&app.id) && !preloading.contains(&app.id));
        let missing: Vec<_> = apps
            .filter_map(|app| match &app.surface {
                Surface::Web { url, .. } => Some((app.id.clone(), url.clone())),
                Surface::Desktop(_) => None,
            })
            .collect();
        self.fetching = Some(cx.spawn(async move |this, cx| {
            for (id, url) in missing {
                let icon = this.update(cx, |this, cx| {
                    // 等的时候可能已经打开过或者移除了
                    let wanted = this.store.get(&id).is_some() && !this.panels.contains_key(&id) && !this.icons.contains_key(&id);
                    wanted.then(|| this.fetch_icon(url, cx))
                });
                let icon = match icon {
                    Ok(Some(icon)) => icon.await,
                    Ok(None) => continue,
                    Err(_) => return,
                };
                let Some(png) = icon else { continue };
                this.update(cx, |this, cx| {
                    if this.store.get(&id).is_some() && !this.icons.contains_key(&id) {
                        this.set_icon(&id, &png, cx);
                    }
                })
                .ok();
            }
        }));
    }

    pub(super) fn fetch_icon(&self, home: String, cx: &mut Context<Self>) -> Task<Option<Vec<u8>>> {
        let host = host_of(&home);
        let zoom = self.panels.values().find_map(|panel| match panel {
            Panel::Web(panel) => {
                let view = panel.read(cx).view().read(cx);
                (host_of(&view.url()) == host).then(|| view.zoom())
            }
            Panel::Desktop(_) => None,
        });
        icon::fetch(&self.profile, home, zoom.unwrap_or(1.), cx)
    }

    fn drop_here(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.drop.take() else { return };
        match self.store.place(id, &place) {
            Ok(Some(group)) => self.name_group(&group, window, cx),
            Ok(None) => {}
            Err(error) => self.report("没能保存应用的排列", error, window, cx),
        }
        cx.notify();
    }

    fn name_group(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.store.dock().group(id).map(|group| group.name.clone()) else { return };
        let form = cx.new(|cx| GroupName::new(name, window, cx));
        let id = id.to_string();
        self.dialog = Some(cx.subscribe_in(&form, window, move |this, _, Named(name): &Named, window, cx| {
            let saved = this.store.rename_group(&id, name);
            window.close_all_dialogs(cx);
            if let Err(error) = saved {
                this.report("没能保存组名", error, window, cx);
            }
            cx.notify();
        }));
        let focus = form.focus_handle(cx);
        window.open_dialog(cx, move |dialog, _, _| form_dialog(dialog, "给这个组起个名字").w(px(340.)).child(form.clone()));
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn tile(&self, id: &str) -> Option<Tile> {
        let named = |id: &str| Some((self.store.get(id)?.name.clone(), self.icons.get(id).cloned()));
        match self.store.dock().group(id) {
            Some(group) => Some(Tile::Group(group.apps.iter().filter_map(|id| named(id)).collect())),
            None => named(id).map(|(name, icon)| Tile::App(name, icon)),
        }
    }

    /// 谁在等回答、谁在工作；一组里先显示要用户处理的
    fn badge(&self, apps: &[String], cx: &App) -> Option<(&'static str, Hsla)> {
        let agents = || apps.iter().filter_map(|id| self.agent(id, cx));
        if agents().any(|agent| agent.pending().is_some()) {
            Some(("在等你回答", cx.theme().warning))
        } else if agents().any(|agent| agent.is_running()) {
            Some(("正在工作", cx.theme().primary))
        } else {
            None
        }
    }

    /// 能拖动、也能接住别的应用的一格
    fn slot(&self, id: &str, content: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let (is_group, grouped) = (self.store.dock().group(id).is_some(), self.store.dock().is_grouped(id));
        let target = id.to_string();
        let line = |top: bool| {
            let line = div().absolute().left(px(4.)).right(px(4.)).h(px(3.)).rounded_full().bg(theme.primary);
            if top { line.top(px(-4.)) } else { line.bottom(px(-4.)) }
        };
        let drop = self.drop.as_ref().filter(|_| cx.has_active_drag());
        let content = content
            .relative()
            .when(drop == Some(&Place::Into(target.clone())), |this| {
                this.child(
                    div().absolute().inset_0().rounded(px(10.)).border_2().border_color(theme.primary).bg(theme.primary.opacity(0.12)),
                )
            })
            .when(drop == Some(&Place::Before(target.clone())), |this| this.child(line(true)))
            .when(drop == Some(&Place::After(target.clone())), |this| this.child(line(false)))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                if !event.bounds.contains(&event.event.position) {
                    return;
                }
                let at = (event.event.position.y - event.bounds.top()) / event.bounds.size.height;
                // 组里不再套组
                let can_join = !grouped && !event.drag(cx).group;
                this.aim(Some(place(&target, at, can_join)), cx);
            }));
        let Some(tile) = self.tile(id) else { return content };
        content.on_drag(Dragged { id: id.into(), group: is_group, tile }, |dragged, offset, _, cx| {
            cx.new(|_| Preview { tile: dragged.tile.clone(), offset })
        })
    }

    fn aim(&mut self, place: Option<Place>, cx: &mut Context<Self>) {
        if self.drop != place {
            self.drop = place;
            cx.notify();
        }
    }

    /// 图标加一行名字；名字放不下时，停在上面能看到全名
    fn labeled(&self, id: &str, name: &str, tile: Div, apps: &[String], selected: bool, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let icon = tile.relative().when_some(self.badge(apps, cx), |this, (text, color)| {
            this.child(
                div()
                    .id("badge")
                    .absolute()
                    .top(px(-3.))
                    .right(px(-3.))
                    .size(px(12.))
                    .rounded_full()
                    .border_2()
                    .border_color(theme.sidebar)
                    .bg(color)
                    .tooltip(tip(text, cx.weak_entity())),
            )
        });
        v_flex()
            .id(ElementId::Name(id.to_string().into()))
            .flex_shrink_0()
            .w_full()
            .items_center()
            .gap(px(3.))
            .py(px(5.))
            .rounded(px(10.))
            .cursor_pointer()
            .when(selected, |this| {
                this.bg(theme.accent).child(
                    div().absolute().left(px(-4.)).top(px(15.)).w(px(3.)).h(px(20.)).rounded_r(px(3.)).bg(theme.primary),
                )
            })
            .hover(|this| this.bg(theme.accent))
            .child(icon)
            // 主对话只有图标，名字停在上面才显示
            .when(id != HOME, |this| {
                this.child(
                    div().w_full().px(px(1.)).text_center().truncate().text_size(px(10.5)).line_height(px(14.)).child(name.to_string()),
                )
            })
            .tooltip(tip(name.to_string(), cx.weak_entity()))
    }

    fn preview_enabled(&self, id: &str, cx: &App) -> Option<bool> {
        let Surface::Web { url, .. } = &self.store.get(id)?.surface else { return None };
        if let Some(Panel::Web(panel)) = self.panels.get(id) {
            return Some(panel.read(cx).preview_enabled());
        }
        Some(crate::web_session::WebSession::open(self.store.app_dir(id), url).preview_enabled())
    }

    fn toggle_preview(&mut self, id: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Panel::Web(panel)) = self.panels.get(id) {
            panel.update(cx, |panel, cx| panel.toggle_preview(cx));
        } else if let Some(Surface::Web { url, .. }) = self.store.get(id).map(|app| &app.surface) {
            crate::web_session::WebSession::open(self.store.app_dir(id), url).toggle_preview();
        }
    }

    fn app_slot(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app = self.store.get(id)?;
        let tile = app_tile(&app.name, self.icons.get(id).cloned(), ICON);
        let view = self.labeled(id, &app.name, tile, &[id.to_string()], self.selected.as_deref() == Some(id), cx);
        let target = id.to_string();
        let slot = self.slot(id, view, cx).on_click(cx.listener(move |this, _, window, cx| this.select(&target, window, cx)));
        let (shell, id) = (cx.weak_entity(), id.to_string());
        let menu = slot.context_menu(move |menu, _, cx| {
            track_menu(&shell, cx);
            let preview = shell.read_with(cx, |shell, cx| shell.preview_enabled(&id, cx)).ok().flatten();
            menu.item(menu_item("打开", &shell, &id, |shell, id, window, cx| shell.select(id, window, cx)))
                .when_some(preview, |menu, enabled| {
                    menu.item(menu_item("保存页面快照", &shell, &id, Shell::toggle_preview).checked(enabled))
                })
                .separator()
                .item(menu_item("删除", &shell, &id, |shell, id, window, cx| shell.confirm_remove(id, window, cx)))
        });
        Some(menu.into_any_element())
    }

    fn group_slot(&self, group: &Group, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = group.id.clone();
        let header = if group.open {
            v_flex()
                .id(ElementId::Name(id.clone().into()))
                .w_full()
                .h(px(22.))
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .cursor_pointer()
                .text_color(theme.muted_foreground)
                .hover(|this| this.text_color(theme.foreground))
                .child(
                    div()
                        .max_w_full()
                        .px_1()
                        .truncate()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(group.name.clone()),
                )
                .tooltip(tip("点一下收起", cx.weak_entity()))
        } else {
            let selected = self.selected.as_ref().is_some_and(|app| group.apps.contains(app));
            let tile = self.tile(&id).map(|tile| tile.view(cx)).unwrap_or_else(div);
            self.labeled(&id, &group.name, tile, &group.apps, selected, cx)
        };
        let toggled = id.clone();
        let header = self.slot(&id, header, cx).on_click(cx.listener(move |this, _, window, cx| {
            if let Err(error) = this.store.toggle_group(&toggled) {
                this.report("没能保存应用的排列", error, window, cx);
            }
            cx.notify();
        }));
        let shell = cx.weak_entity();
        let header = header.context_menu(move |menu, _, cx| {
            track_menu(&shell, cx);
            menu.item(menu_item("重命名", &shell, &id, |shell, id, window, cx| shell.name_group(id, window, cx))).item(menu_item(
                "解散这个组",
                &shell,
                &id,
                |shell, id, window, cx| {
                    if let Err(error) = shell.store.dissolve_group(id) {
                        shell.report("没能保存应用的排列", error, window, cx);
                    }
                    cx.notify();
                },
            ))
        });
        if !group.open {
            return header.into_any_element();
        }
        let apps: Vec<_> = group.apps.iter().filter_map(|id| self.app_slot(id, cx)).collect();
        v_flex()
            .flex_shrink_0()
            .w_full()
            .gap_1()
            .rounded(px(12.))
            .bg(theme.primary.opacity(0.07))
            .child(header)
            .children(apps)
            .into_any_element()
    }

    pub(super) fn dock(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let items: Vec<_> = self
            .store
            .dock()
            .items()
            .iter()
            .filter_map(|item| match item {
                Item::App(id) => self.app_slot(id, cx),
                Item::Group(group) => Some(self.group_slot(group, cx)),
            })
            .collect();
        let logo = div().size(px(ICON)).flex_shrink_0().child(img("logo.png").size_full());
        let home = self
            .labeled(HOME, "首页", logo, &[HOME.into()], self.selected.is_none(), cx)
            .relative()
            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx)));
        // 拖到下面的空白处就是放到最后
        let at_end = self.drop == Some(Place::End) && cx.has_active_drag();
        let end = div()
            .id("dock-end")
            .relative()
            .flex_1()
            .min_h(px(24.))
            .when(at_end, |this| {
                this.child(div().absolute().top(px(-4.)).left(px(4.)).right(px(4.)).h(px(3.)).rounded_full().bg(theme.primary))
            })
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| {
                if event.bounds.contains(&event.event.position) {
                    this.aim(Some(Place::End), cx);
                }
            }));
        v_flex()
            .id("dock")
            .w(px(DOCK_WIDTH))
            .h_full()
            .flex_shrink_0()
            .pb_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| {
                if !event.bounds.contains(&event.event.position) {
                    this.aim(None, cx);
                }
            }))
            .on_drop(cx.listener(|this, dragged: &Dragged, window, cx| this.drop_here(&dragged.id, window, cx)))
            .child(drag_area("dock-top").h(px(44.)).flex_shrink_0())
            .child(div().flex_shrink_0().px_1().child(home))
            .child(div().flex_shrink_0().mx_3().my_1p5().h(px(1.)).bg(theme.border))
            .child(
                v_flex().id("dock-apps").flex_1().min_h_0().overflow_y_scroll().px_1().gap_1p5().children(items).child(end),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .when(self.selected.is_some() && self.store.layout.chat_collapsed, |this| {
                        this.child(
                            Button::new("open-chat")
                                .ghost()
                                .icon(Icon::default().path("icons/panel-left.svg"))
                                .tooltip("打开对话栏")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_chat(cx))),
                        )
                    })
                    .child(
                        Button::new("settings")
                            .ghost()
                            .icon(Icon::default().path("icons/settings.svg"))
                            .tooltip("设置")
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    ),
            )
    }
}
