//! ROOT module pages, adapted to this UI from skyward-pudding (GPL-3.0).
use super::*;
use crate::texts::root_modules as said;

pub const PER_PAGE: usize = 6;

pub fn modules(cx: &Ctx) -> Frame {
    let (t, f, s, l) = (cx.t, cx.f, cx.state, cx.state.lang);
    let mut c = long_page(cx);
    let top = t.m.content_top;
    let mut out = Vec::new();
    if !s.data.storage_open() {
        let y = widgets::paragraph(&mut c, t, f, top, l.pick(texts::toast::DECRYPT_FIRST));
        let list = widgets::list(
            &mut c,
            t,
            f,
            y + t.m.card_gap,
            &[Row::new(l.pick(texts::page::DECRYPT)).icon(BLUE, Icon::Lock)],
        );
        out.extend(hits(&list.rows, &[Action::Open(Screen::Decrypt)]));
        return Frame::new(t, fit(c, t, list.bottom), out, l.pick(said::TITLE), top);
    }
    let tools = widgets::list(
        &mut c,
        t,
        f,
        top,
        &[
            Row::new(l.pick(said::INSTALL_ZIP)).icon(GREEN, Icon::Install),
            Row::new(l.pick(said::SEARCH))
                .icon(BLUE, Icon::Folder)
                .trail(Trail::Value(&s.module_search)),
            Row::new(l.pick(said::REFRESH)).icon(SLATE, Icon::Layers),
        ],
    );
    out.extend(hits(
        &tools.rows,
        &[
            Action::ModulePick,
            Action::Open(Screen::ModuleSearch),
            Action::ModuleRefresh,
        ],
    ));
    let mut y = tools.bottom + t.m.card_gap;
    y = widgets::footnote(&mut c, t, f, y, l.pick(said::NEXT_START));
    if s.module_managers
        .contains(&skyward_install::root_modules::Manager::KernelSu)
    {
        y = widgets::footnote(&mut c, t, f, y, l.pick(said::KERNELSU_RECOVERY));
    }
    if s.module_managers
        .contains(&skyward_install::root_modules::Manager::APatch)
    {
        y = widgets::footnote(&mut c, t, f, y, l.pick(said::APATCH_ANDROID_ONLY));
    }
    match &s.modules {
        None => y = widgets::paragraph(&mut c, t, f, y, l.pick(said::READING)),
        Some(Err(why)) => {
            y = widgets::paragraph(&mut c, t, f, y, l.pick(said::NOT_READ));
            y = widgets::footnote(&mut c, t, f, y, why);
        }
        Some(Ok(list)) => {
            let found = s.matching_modules();
            let pages = found.len().div_ceil(PER_PAGE).max(1);
            let page = s.module_page.min(pages - 1);
            if found.is_empty() {
                y = widgets::paragraph(&mut c, t, f, y, l.pick(said::EMPTY));
            } else {
                let shown: Vec<_> = found
                    .iter()
                    .skip(page * PER_PAGE)
                    .take(PER_PAGE)
                    .copied()
                    .collect();
                let rows: Vec<_> = shown
                    .iter()
                    .map(|&k| {
                        let m = &list[k];
                        let sub = if m.removing {
                            l.pick(said::REMOVING)
                        } else if m.pending {
                            l.pick(said::PENDING)
                        } else if !m.enabled {
                            l.pick(said::OFF)
                        } else {
                            m.note.as_str()
                        };
                        Row::new(&m.name)
                            .icon(if m.enabled { PURPLE } else { SLATE }, Icon::Layers)
                            .subtitle(sub)
                    })
                    .collect();
                let list = widgets::list(&mut c, t, f, y + t.m.card_gap, &rows);
                out.extend(hits(
                    &list.rows,
                    &shown
                        .iter()
                        .copied()
                        .map(Action::ModuleOpen)
                        .collect::<Vec<_>>(),
                ));
                y = list.bottom;
            }
            if pages > 1 {
                let counter = format!("{}/{}", page + 1, pages);
                let mut rows = vec![Row::new(&counter).trail(Trail::None)];
                let mut acts = vec![Action::ModulePage(0)];
                if page > 0 {
                    rows.push(Row::new(l.pick(said::PREVIOUS)));
                    acts.push(Action::ModulePage(-1));
                }
                if page + 1 < pages {
                    rows.push(Row::new(l.pick(said::NEXT)));
                    acts.push(Action::ModulePage(1));
                }
                let pager = widgets::list(&mut c, t, f, y + t.m.card_gap, &rows);
                out.extend(hits(&pager.rows[1..], &acts[1..]));
                y = pager.bottom;
            }
        }
    }
    Frame::new(t, fit(c, t, y), out, l.pick(said::TITLE), top)
}

pub fn info(cx: &Ctx) -> Frame {
    let (t, f, s, l) = (cx.t, cx.f, cx.state, cx.state.lang);
    let mut c = long_page(cx);
    let top = t.m.content_top;
    let mut out = Vec::new();
    let Some(m) = s.picked_module().filter(|_| s.data.storage_open()) else {
        let y = widgets::paragraph(&mut c, t, f, top, l.pick(said::NOT_READ));
        return Frame::new(t, fit(c, t, y), out, l.pick(said::TITLE), top);
    };
    let facts = [
        (l.pick(texts::files::NAME), m.name.clone()),
        ("ID", m.id.clone()),
        (
            l.pick(texts::common::LOCATION),
            format!(
                "/data/adb/{}/{}",
                if m.pending {
                    "modules_update"
                } else {
                    "modules"
                },
                m.id
            ),
        ),
    ];
    let mut y = widgets::info_card(&mut c, t, f, top, &facts);
    for text in [&m.note, &m.about] {
        if !text.is_empty() {
            y = widgets::paragraph(&mut c, t, f, y, text);
        }
    }
    if m.pending {
        y = widgets::footnote(&mut c, t, f, y, l.pick(said::PENDING));
    }
    let actions = widgets::list(
        &mut c,
        t,
        f,
        y + t.m.card_gap,
        &[
            Row::new(l.pick(if m.enabled { said::ON } else { said::OFF }))
                .icon(PURPLE, Icon::Layers)
                .trail(Trail::Switch(m.enabled)),
            Row::new(l.pick(if m.removing {
                said::KEEP
            } else {
                said::UNINSTALL
            }))
            .icon(RED, Icon::Wipe)
            .tint(t.pal.danger),
        ],
    );
    out.extend(hits(
        &actions.rows,
        &[Action::ModuleToggle, Action::ModuleRemove],
    ));
    y = widgets::footnote(&mut c, t, f, actions.bottom, l.pick(said::NEXT_START));
    if m.removing {
        y = widgets::footnote(&mut c, t, f, y, l.pick(said::REMOVING));
    }
    if s.module_confirm {
        let (label, danger) = confirm_label(Confirm::DeleteModule, s);
        let track = widgets::confirm(&mut c, t, f, y + t.m.dp(24.0), label, danger, s.confirm);
        out.push(Hit {
            rect: track,
            action: Action::Confirm(Confirm::DeleteModule),
        });
        y = track.y + track.h;
    }
    Frame::new(t, fit(c, t, y), out, l.pick(said::TITLE), top)
}

pub fn install(cx: &Ctx) -> Frame {
    let (t, f, s, l) = (cx.t, cx.f, cx.state, cx.state.lang);
    let mut c = long_page(cx);
    let top = t.m.content_top;
    let mut out = Vec::new();
    let Some(job) = &s.module_job else {
        return Frame::new(t, c, out, l.pick(said::INSTALL_ZIP), top);
    };
    let mut y = widgets::paragraph(&mut c, t, f, top, &job.path);
    if job.running {
        y = widgets::paragraph(&mut c, t, f, y, l.pick(said::INSTALLING));
    } else if let Some(result) = &job.result {
        y = widgets::paragraph(
            &mut c,
            t,
            f,
            y,
            l.pick(if result.is_ok() {
                said::INSTALLED
            } else {
                said::FAILED
            }),
        );
        y = widgets::footnote(&mut c, t, f, y, result.as_deref().unwrap_or_else(|why| why));
    } else if !s.data.storage_open() {
        y = widgets::paragraph(&mut c, t, f, y, l.pick(texts::toast::DECRYPT_FIRST));
    } else if s.module_managers.is_empty() {
        y = widgets::paragraph(&mut c, t, f, y, l.pick(said::NO_INSTALLER));
    } else {
        y = widgets::footnote(&mut c, t, f, y, l.pick(said::CHOOSE_MANAGER));
        let rows: Vec<_> = s
            .module_managers
            .iter()
            .map(|m| Row::new(m.name()).trail(Trail::Switch(s.module_manager == Some(*m))))
            .collect();
        let list = widgets::list(&mut c, t, f, y + t.m.card_gap, &rows);
        out.extend(hits(
            &list.rows,
            &s.module_managers
                .iter()
                .copied()
                .map(Action::ModuleManager)
                .collect::<Vec<_>>(),
        ));
        y = list.bottom;
        if s.module_manager
            .is_some_and(|m| !m.can_install_in_recovery())
        {
            y = widgets::paragraph(
                &mut c,
                t,
                f,
                y + t.m.card_gap,
                l.pick(said::APATCH_ANDROID_ONLY),
            );
        } else if s.module_manager.is_some() {
            if s.module_manager == Some(skyward_install::root_modules::Manager::KernelSu) {
                y = widgets::footnote(
                    &mut c,
                    t,
                    f,
                    y + t.m.card_gap,
                    l.pick(said::KERNELSU_RECOVERY),
                );
            }
            let (label, danger) = confirm_label(Confirm::InstallModule, s);
            let track = widgets::confirm(&mut c, t, f, y + t.m.dp(24.0), label, danger, s.confirm);
            out.push(Hit {
                rect: track,
                action: Action::Confirm(Confirm::InstallModule),
            });
            y = track.y + track.h;
        }
    }
    for line in job.output.iter().rev().take(12).rev() {
        y = widgets::footnote(&mut c, t, f, y, line);
    }
    Frame::new(t, fit(c, t, y), out, l.pick(said::INSTALL_ZIP), top)
}

pub fn search(cx: &Ctx) -> Frame {
    let (t, f, s, l) = (cx.t, cx.f, cx.state, cx.state.lang);
    let mut c = page(cx);
    let mut out = Vec::new();
    let (at, cancel) = widgets::search_layout(t);
    let field = widgets::search_field(
        &mut c,
        t,
        f,
        at.x,
        at.w,
        at.y + at.h / 2.0,
        &s.module_search,
        l.pick(said::SEARCH),
    );
    widgets::cancel_button(&mut c, t, cancel);
    out.push(Hit {
        rect: cancel,
        action: Action::CloseSearch,
    });
    let top = field.field.y + field.field.h + t.m.dp(12.0);
    let kb_top = t.m.h as f32 - widgets::keyboard_height(t);
    if let Some(Ok(modules)) = &s.modules {
        let shown: Vec<_> = s.matching_modules().into_iter().take(3).collect();
        let rows: Vec<_> = shown
            .iter()
            .map(|&k| Row::new(&modules[k].name).subtitle(&modules[k].id))
            .collect();
        let list = widgets::list(&mut c, t, f, top, &rows);
        out.extend(
            list.rows
                .iter()
                .zip(shown)
                .filter(|(r, _)| r.y + r.h <= kb_top)
                .map(|(&rect, k)| Hit {
                    rect,
                    action: Action::ModuleOpen(k),
                }),
        );
    }
    keyboard_hits(&mut c, t, f, s, l.pick(texts::search::SEARCH), &mut out);
    if let Some(rect) = field.clear {
        out.push(Hit {
            rect,
            action: Action::ClearSearch,
        });
    }
    Frame {
        back: false,
        header: false,
        caret: Some(field.caret),
        ..Frame::new(t, c, out, l.pick(said::SEARCH), 0.0)
    }
}
