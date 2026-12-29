//! 自动测试用的命令，见 control.rs。坐标都相对窗口左上角。

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use serde_json::{Value, json};

use crate::agent::Item;
use crate::agent::models::{Api, Pick, Provider};
use crate::ime;
use crate::shell::Shell;
use crate::store::DesktopApp;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// 自动测试时窗口在后台，有些只在前台生效的行为也要能测到
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn serve(requests: async_channel::Receiver<crate::control::Request>, shell: Entity<Shell>, window: AnyWindowHandle, cx: &mut App) {
    ENABLED.store(true, Ordering::Relaxed);
    cx.spawn(async move |cx| {
        while let Ok((line, reply)) = requests.recv().await {
            // 窗口被别的窗口盖住时系统不让它画，点击就会按旧的界面算，所以先画一遍
            window
                .update(cx, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .ok();
            let value = match run(&line, &shell, window, cx).await {
                Ok(value) => json!({ "ok": value }),
                Err(error) => json!({ "error": error }),
            };
            reply.send(value).await.ok();
        }
    })
    .detach();
}

fn fail(error: impl std::fmt::Display) -> String {
    error.to_string()
}

async fn run(line: &str, shell: &Entity<Shell>, window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<Value, String> {
    let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
    let point = || {
        let (x, y) = rest.split_once(' ').ok_or("要写 x y")?;
        let number = |text: &str| text.trim().parse::<f32>().map_err(fail);
        Ok::<_, String>(gpui_kit::point(px(number(x)?), px(number(y)?)))
    };
    match command {
        "status" => return window.update(cx, |_, window, cx| status(shell.read(cx), window, cx)).map_err(fail),
        "resize" => {
            let bounds = point()?;
            window.update(cx, |_, window, _| window.resize(size(bounds.x, bounds.y))).map_err(fail)?;
        }
        "dashboard" => {
            let view = cx.update(|cx| shell.read(cx).dashboard().map(|d| d.read(cx).view.clone())).ok_or("请先回到首页")?;
            let snapshot = r#"new Promise(resolve => {
                const {port1, port2} = new MessageChannel();
                const done = value => { port1.close(); resolve(value); };
                port1.onmessage = event => done(event.data);
                setTimeout(() => done(null), 500);
                document.querySelector("iframe")?.contentWindow.postMessage("inspect-dashboard", "*", [port2]);
            })"#;
            return cx.update(|cx| view.read(cx).evaluate(snapshot, cx)).await;
        }
        "eval" => {
            let task = window
                .update(cx, |_, _, cx| shell.read(cx).web().map(|panel| panel.read(cx).page().read(cx).evaluate(rest, cx)))
                .map_err(fail)?
                .ok_or("没有打开网页")?;
            return task.await;
        }
        "select" => {
            let index = rest.trim().parse::<usize>().map_err(fail)?;
            window
                .update(cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| {
                        let id = shell.store().apps().get(index).map(|app| app.id.clone()).ok_or("没有这个应用")?;
                        shell.select(&id, window, cx);
                        Ok::<_, String>(())
                    })
                })
                .map_err(fail)??;
        }
        "home" => {
            window.update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.go_home(window, cx))).map_err(fail)?;
        }
        "add" => {
            let (name, url) = rest.split_once('=').ok_or("要写 名字=网址")?;
            window
                .update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.add_web(url, name, None, cx).map(|app| shell.select(&app.id, window, cx))))
                .map_err(fail)?
                .map_err(fail)?;
        }
        // desktop 名字=bundle id
        "desktop" => {
            let (name, id) = rest.split_once('=').ok_or("要写 名字=bundle id")?;
            let target = DesktopApp { bundle_id: (!id.is_empty()).then(|| id.into()), launch_path: None };
            window
                .update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.add_desktop(name, target, cx).map(|app| shell.select(&app.id, window, cx))))
                .map_err(fail)?
                .map_err(fail)?;
        }
        // window 标题里的一段
        "window" => window
            .update(cx, |_, window, cx| {
                let panel = shell.read(cx).desktop().cloned().ok_or("没有打开桌面软件")?;
                let found = panel.read(cx).view().windows.iter().find(|window| window.title.contains(rest)).map(|window| window.id);
                let id = found.ok_or("没有这个窗口")?;
                panel.update(cx, |panel, cx| panel.choose(id, window, cx));
                Ok::<_, String>(())
            })
            .map_err(fail)??,
        "remove" => {
            window
                .update(cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| {
                        if let Some(id) = shell.selected().map(|app| app.id.clone()) {
                            shell.remove(&id, window, cx);
                        }
                    })
                })
                .map_err(fail)?;
        }
        "focus" => {
            window
                .update(cx, |_, window, cx| {
                    let shell = shell.read(cx);
                    let focus = match rest {
                        "page" => shell.web().map(|panel| panel.read(cx).page().focus_handle(cx)),
                        _ => shell.chat().map(|chat| chat.read(cx).view().focus_handle(cx)),
                    };
                    if let Some(focus) = focus {
                        focus.focus(window, cx);
                    }
                })
                .map_err(fail)?;
        }
        "mark" | "commit" => {
            let input = if command == "mark" { ime::Input::Mark(rest.into()) } else { ime::Input::Commit(rest.into()) };
            window.update(cx, |_, window, _| ime::send(window, input)).map_err(fail)??;
        }
        "field" => {
            let field = ime::focused_field()?;
            if !field.is_null() {
                return Ok(field);
            }
            // 没有回答时说清楚卡在哪：窗口不在最前面，还是我们自己没报告焦点
            return window
                .update(cx, |_, window, _| {
                    let tree: Value =
                        window.debug_a11y_tree_json().and_then(|tree| serde_json::from_str(&tree).ok()).unwrap_or_default();
                    let focus = tree["gpui_focus"].as_str().map(|id| tree["nodes"][id].clone());
                    json!({ "role": null, "active": window.is_window_active(), "focus": focus })
                })
                .map_err(fail);
        }
        "key" => {
            let keystroke = Keystroke::parse_with_os(rest, cx.update(|cx| cx.platform_info().os)).map_err(fail)?;
            let handled = window.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx)).map_err(fail)?;
            return Ok(json!(handled));
        }
        // 按键盘打字，不经过输入法
        "type" => {
            for letter in rest.chars() {
                let text = letter.to_string();
                let keystroke = Keystroke { key: text.to_lowercase(), key_char: Some(text), ..Default::default() };
                window.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx)).map_err(fail)?;
            }
        }
        "move" | "drag" => {
            let (position, pressed) = (point()?, (command == "drag").then_some(MouseButton::Left));
            window.update(cx, |_, window, cx| mouse_move(position, pressed, window, cx)).map_err(fail)?;
        }
        "down" | "up" | "click" | "rightclick" => {
            let position = point()?;
            window
                .update(cx, |_, window, cx| {
                    let button = if command == "rightclick" { MouseButton::Right } else { MouseButton::Left };
                    let (modifiers, click_count) = (Modifiers::default(), 1);
                    if command != "up" {
                        mouse_move(position, None, window, cx);
                        let event = MouseDownEvent { button, position, modifiers, click_count, first_mouse: false };
                        window.dispatch_event(PlatformInput::MouseDown(event), cx);
                    }
                    if command != "down" {
                        let event = MouseUpEvent { button, position, modifiers, click_count };
                        window.dispatch_event(PlatformInput::MouseUp(event), cx);
                    }
                })
                .map_err(fail)?;
        }
        "say" => {
            window
                .update(cx, |_, window, cx| {
                    let chat = shell.read(cx).chat().cloned().ok_or("没有打开应用")?;
                    let view = chat.read(cx).view().clone();
                    sewana_ui::ChatView::set_draft(&view, rest, window, cx);
                    view.update(cx, |view, cx| view.submit(window, cx));
                    Ok::<_, String>(())
                })
                .map_err(fail)??;
        }
        "answer" | "stop" | "reset" => cx.update(|cx| {
            let chat = shell.read(cx).chat().ok_or("没有打开应用")?.read(cx);
            let agent = chat.agent().clone();
            let view = chat.view().clone();
            match command {
                "reset" => agent.update(cx, |agent, cx| agent.reset(cx).map_err(fail)),
                _ => {
                    let event = if command == "stop" {
                        sewana_ui::ChatEvent::Cancel
                    } else {
                        let ask = agent.read(cx).pending().ok_or("没有待确认的请求")?;
                        sewana_ui::ChatEvent::Answer { interrupt_id: ask.id.clone(), approved: rest == "yes" }
                    };
                    view.update(cx, |_, cx| cx.emit(event));
                    Ok(())
                }
            }
        })?,
        "settings" => {
            window.update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx))).map_err(fail)?;
        }
        "provider" | "route" => {
            window
                .update(cx, |_, window, cx| {
                    let page = shell.read(cx).settings().ok_or("没有打开设置")?.read(cx).model.clone();
                    page.update(cx, |form, cx| {
                        if command == "provider" {
                            let (protocol, name) = rest.split_once(' ').ok_or("需要协议和名称")?;
                            let mut p = Provider::new("custom");
                            p.api = match protocol {
                                "chat" => Api::Chat,
                                "gemini" => Api::Gemini,
                                "messages" => Api::Messages,
                                "responses" => Api::Responses,
                                _ => return Err("协议不支持".into()),
                            };
                            p.name = name.to_string();
                            form.edit(Some(p), false, window, cx);
                        } else {
                            let mut parts = rest.split_whitespace();
                            let target = parts.next().ok_or("缺少对话")?;
                            let pick = if let Some(index) = parts.next() {
                                let c = form.models.snapshot();
                                let p = c.providers.get(index.parse::<usize>().map_err(fail)?).ok_or("没有这个服务商")?;
                                Some(Pick {
                                    provider: p.id.clone(),
                                    model: parts.next().unwrap_or(&p.preferred).into(),
                                    effort: parts.next().map(String::from),
                                })
                            } else {
                                None
                            };
                            form.models.route(target, pick).map_err(fail)?;
                        }
                        Ok::<_, String>(())
                    })
                })
                .map_err(fail)??;
        }
        "connect" | "choose" | "probe" | "save" => window
            .update(cx, |_, window, cx| {
                let settings = shell.read(cx).settings().ok_or("没有打开设置")?.read(cx).model.clone();
                settings.update(cx, |settings, cx| match command {
                    "connect" => {
                        let (url, key) = rest.split_once(' ').unwrap_or((rest, ""));
                        if settings.preset_id() != Some("custom") {
                            let first = settings.models.snapshot().providers.into_iter().find(|p| p.preset == "custom");
                            let editing = first.is_some();
                            settings.edit(Some(first.unwrap_or_else(|| Provider::new("custom"))), editing, window, cx);
                        }
                        let (url_field, key_field) = settings.fields();
                        let (url_field, key_field) = (url_field.clone(), key_field.clone());
                        url_field.update(cx, |field, cx| field.set_value(url.to_string(), window, cx));
                        key_field.update(cx, |field, cx| field.set_value(key.to_string(), window, cx));
                        settings.connect(cx);
                    }
                    "choose" => settings.choose(rest, cx),
                    "probe" => settings.probe(cx),
                    _ => settings.save(cx),
                });
                Ok::<_, String>(())
            })
            .map_err(fail)??,
        "dark" | "light" => cx.update(|cx| {
            let mode = if command == "dark" { ThemeMode::Dark } else { ThemeMode::Light };
            Theme::change(mode, None, cx);
            cx.refresh_windows();
        }),
        "quit" => cx.update(|cx| crate::request_quit(shell, cx)),
        _ => return Err(format!("不认识的命令：{command}")),
    }
    Ok(json!(true))
}

fn status(shell: &Shell, window: &Window, cx: &App) -> Value {
    let panel = shell.web().map(|panel| panel.read(cx));
    let page = panel.map(|panel| panel.page().read(cx));
    let chat = shell.chat().map(|chat| chat.read(cx));
    let agent = chat.map(|chat| chat.agent().read(cx));
    let settings = shell.settings();
    let settings = settings.map(|settings| settings.read(cx));
    let transcript = agent.map(|agent| agent.transcript(cx));
    let settings_status = settings.map(|page| {
        let settings = page.model.read(cx);
        json!({
            "section": page.section(),
            "filtered": page.active_filter(window, cx).is_some(),
            "providerForm": settings.preset_id().is_some(),
            "preset": settings.preset_id(),
            "busy": settings.is_busy(),
            "tested": settings.tested(),
            "error": settings.error(),
            "vision": settings.vision(),
            "models": settings.connection().map(|connection| connection.models.len()),
        })
    });
    let size = window.viewport_size();
    json!({
        "pid": std::process::id(),
        "chromium": gpui_web::chromium_version(),
        "engineError": gpui_web::engine_error(),
        "apps": shell.store().apps(),
        "dock": shell.store().dock(),
        "selected": shell.selected().map(|app| app.name.clone()),
        "url": page.map(|page| page.url()),
        "targetId": page.and_then(|page| page.target_id()),
        "title": page.map(|page| page.title()),
        "loading": page.map(|page| page.is_loading()),
        "preview": panel.is_some_and(|panel| panel.showing_preview()),
        "zoom": page.map(|page| page.zoom()),
        "pageSize": page.map(|page| page.size()),
        "failure": panel.and_then(|panel| panel.failure(cx)),
        "popup": panel.is_some_and(|panel| panel.has_popup()),
        "bar": panel.is_some_and(|panel| panel.bar_is_open()),
        "notice": panel.is_some_and(|panel| panel.has_notice()),
        "address": panel.map(|panel| panel.address().read(cx).value().to_string()),
        "windows": shell.desktop().map(|panel| panel.read(cx).view().windows.iter().map(|window| window.title.clone()).collect::<Vec<_>>()),
        "window": shell.desktop().and_then(|panel| panel.read(cx).view().current.as_ref().map(|window| window.title.clone())),
        "frames": shell.desktop().map(|panel| panel.read(cx).frames()),
        "permitted": shell.desktop().map(|panel| panel.read(cx).permissions().ready()),
        "desktopProblem": shell.desktop().and_then(|panel| panel.read(cx).problem().map(str::to_string)),
        "chatRows": chat.map(|chat| chat.view().read(cx).row_count()),
        "chatRunning": chat.map(|chat| chat.view().read(cx).model().read(cx).thread.is_running()),
        "composer": chat.map(|chat| chat.view().read(cx).composer().read(cx).value().to_string()),
        "messages": transcript.as_ref().map(|items| items.iter().filter_map(|item| match item {
            Item::User { text } => Some(text.clone()),
            _ => None,
        }).collect::<Vec<_>>()),
        "transcript": transcript,
        "streaming": agent.and_then(|agent| agent.thread().read(cx).thread.messages.iter().rev().find(|m| m.streaming).map(|m| &m.content)),
        "running": agent.is_some_and(|agent| agent.is_running()),
        "ask": agent.and_then(|agent| agent.pending()).map(|ask| ask.title.clone()),
        "askDetail": agent.and_then(|agent| agent.pending()).map(|ask| ask.detail.clone()),
        "settings": settings_status,
        "size": [f32::from(size.width), f32::from(size.height)],
        "panelLeft": shell.panel_left(window),
    })
}

fn mouse_move(position: Point<Pixels>, pressed_button: Option<MouseButton>, window: &mut Window, cx: &mut App) {
    let event = MouseMoveEvent { position, pressed_button, modifiers: Modifiers::default() };
    window.dispatch_event(PlatformInput::MouseMove(event), cx);
}
