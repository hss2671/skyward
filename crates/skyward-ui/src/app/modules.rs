//! Module list, details and installer state, adapted from skyward-pudding.

use super::*;
pub use skyward_install::root_modules::ModuleRow;
pub const MODULE_BUSY: Text = texts::toast::back::WAIT;

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleJob {
    pub path: String,
    pub running: bool,
    pub result: Option<Result<String, String>>,
    pub output: Vec<String>,
}

impl State {
    pub fn picked_module(&self) -> Option<&ModuleRow> {
        self.modules
            .as_ref()?
            .as_ref()
            .ok()?
            .iter()
            .find(|m| Some(&m.id) == self.module_id.as_ref())
    }

    pub fn matching_modules(&self) -> Vec<usize> {
        let query = self.module_search.as_str().trim().to_lowercase();
        self.modules
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|rows| {
                rows.iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        query.is_empty()
                            || [&m.id, &m.name, &m.note, &m.about]
                                .iter()
                                .any(|s| s.to_lowercase().contains(&query))
                    })
                    .map(|(k, _)| k)
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl App {
    pub fn set_modules(
        &mut self,
        rows: Result<Vec<ModuleRow>, String>,
        managers: Vec<skyward_install::root_modules::Manager>,
    ) {
        self.state.modules = Some(rows);
        if !self
            .state
            .module_manager
            .is_some_and(|m| managers.contains(&m))
        {
            self.state.module_manager = (managers.len() == 1).then(|| managers[0]);
        }
        self.state.module_managers = managers;
        self.refresh();
    }

    pub fn module_output(&mut self, line: String) {
        if let Some(job) = &mut self.state.module_job {
            if job.output.len() == 200 {
                job.output.remove(0);
            }
            job.output.push(line);
            self.refresh();
        }
    }

    pub fn module_ended(&mut self, result: Result<String, String>, now: u64) {
        if let Some(job) = &mut self.state.module_job {
            job.running = false;
            job.result = Some(result);
        }
        self.wake(now);
        self.refresh();
    }

    pub(super) fn module_package(&mut self, path: String) {
        if self.state.module_selecting && self.screen() == Screen::Files {
            self.leave(true);
            self.stack.pop();
            self.settle_page();
        }
        self.state.module_selecting = false;
        self.state.module_job = Some(ModuleJob {
            path,
            running: false,
            result: None,
            output: Vec::new(),
        });
        self.state.confirm = 0.0;
        self.open(Screen::ModuleInstall);
    }
}

impl App {
    pub(super) fn module_action(&mut self, action: Action, now: u64) -> Vec<Effect> {
        if self.state.module_job.as_ref().is_some_and(|j| j.running) {
            self.say(self.state.lang.pick(texts::toast::back::WAIT), now);
            return Vec::new();
        }
        if action == Action::ModuleCancel {
            if self.state.module_selecting && self.screen() == Screen::Files {
                self.state.module_selecting = false;
                self.state.clip = None;
                self.leave(true);
                self.stack.pop();
                self.settle_page();
                self.refresh();
            }
            return Vec::new();
        }
        if !self.state.data.storage_open() {
            self.say(self.state.lang.pick(texts::toast::DECRYPT_FIRST), now);
            return Vec::new();
        }
        match action {
            Action::ModuleOpen(k) => {
                if let Some(m) = self
                    .state
                    .modules
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|r| r.get(k))
                {
                    self.state.module_id = Some(m.id.clone());
                    self.state.module_confirm = false;
                    self.open(Screen::ModuleInfo);
                }
            }
            Action::ModuleToggle => {
                if let Some(m) = self.state.picked_module() {
                    return vec![Effect::ModuleSwitch(m.id.clone(), !m.enabled)];
                }
            }
            Action::ModuleRemove => {
                if let Some(m) = self.state.picked_module() {
                    if m.removing {
                        return vec![Effect::ModuleRemove(m.id.clone(), false)];
                    }
                    self.state.module_confirm = true;
                    self.state.confirm = 0.0;
                    self.refresh();
                }
            }
            Action::ModuleRefresh => return vec![Effect::ReadModules],
            Action::ModulePick => {
                self.state.module_selecting = true;
                self.state.file_serve_selecting = false;
                self.state.clip = None;
                self.state.files = Folder::new("/sdcard");
                self.open(Screen::Files);
                return self.arrive_at(Screen::Files);
            }
            Action::InstallAsModule => {
                if self.state.file.as_ref().is_some_and(|e| {
                    e.kind == FileKind::File && e.name.to_ascii_lowercase().ends_with(".zip")
                }) {
                    self.module_package(self.entry_path());
                    return self.arrive_at(Screen::ModuleInstall);
                }
            }
            Action::ModuleManager(m) => {
                if self.state.module_managers.contains(&m) {
                    self.state.module_manager = Some(m);
                    self.state.confirm = 0.0;
                    self.refresh();
                }
            }
            Action::ModulePage(step) => {
                let last = self
                    .state
                    .matching_modules()
                    .len()
                    .div_ceil(6)
                    .saturating_sub(1);
                self.state.module_page = self
                    .state
                    .module_page
                    .saturating_add_signed(step as isize)
                    .min(last);
                self.top_mut().1 = 0.0;
                // The pager belongs to the old layout. Drop its pressed-row
                // animation and scrolling before drawing the new page.
                self.settle_page();
                self.refresh();
            }
            _ => {}
        }
        Vec::new()
    }

    pub(super) fn module_confirmed(&mut self, which: Confirm, now: u64) -> Vec<Effect> {
        if !self.state.data.storage_open()
            || self.state.module_job.as_ref().is_some_and(|j| j.running)
        {
            return Vec::new();
        }
        self.state.confirm = 0.0;
        match which {
            Confirm::DeleteModule
                if self.screen() == Screen::ModuleInfo && self.state.module_confirm =>
            {
                self.state.module_confirm = false;
                if let Some(m) = self.state.picked_module() {
                    return vec![Effect::ModuleRemove(m.id.clone(), true)];
                }
            }
            Confirm::InstallModule if self.screen() == Screen::ModuleInstall => {
                if let Some(manager) = self
                    .state
                    .module_manager
                    .filter(|m| self.state.module_managers.contains(m))
                    && let Some(job) = self
                        .state
                        .module_job
                        .as_mut()
                        .filter(|j| j.result.is_none())
                {
                    if !manager.can_install_in_recovery() {
                        self.say(
                            self.state
                                .lang
                                .pick(texts::root_modules::APATCH_ANDROID_ONLY),
                            now,
                        );
                        return Vec::new();
                    }
                    job.running = true;
                    job.output.clear();
                    let path = job.path.clone();
                    self.wake(now);
                    self.refresh();
                    return vec![Effect::ModuleInstall { path, manager }];
                }
            }
            _ => {}
        }
        self.refresh();
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;
    use skyward_install::root_modules::Manager;

    fn row(id: &str) -> ModuleRow {
        ModuleRow {
            id: id.into(),
            name: format!("Module {id}"),
            note: "v1 · Author".into(),
            about: "Description".into(),
            enabled: true,
            removing: false,
            pending: false,
        }
    }
    fn app() -> App {
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.data = Data::Open;
        app.set_modules(Ok(vec![row("one"), row("two")]), vec![Manager::Magisk]);
        app.act(Action::Open(Screen::Modules), 0);
        app
    }
    #[test]
    fn home_offers_modules_and_locked_data_cannot_mutate_or_read() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        let frame = app.frame(&f, &i);
        let files = frame
            .hits
            .iter()
            .position(|h| h.action == Action::Open(Screen::Files))
            .unwrap();
        let modules = frame
            .hits
            .iter()
            .position(|h| h.action == Action::Open(Screen::Modules))
            .unwrap();
        assert!(modules > files);
        assert!(app.act(Action::Open(Screen::Modules), 0).is_empty());
        assert!(app.act(Action::ModuleRefresh, 0).is_empty());
        assert!(app.act(Action::ModulePick, 0).is_empty());
        assert!(app.confirmed(Confirm::InstallModule, 0).is_empty());
        assert!(
            app.frame(&f, &i)
                .hits
                .iter()
                .any(|h| h.action == Action::Open(Screen::Decrypt))
        );
        app.act(Action::Back, 0);
        assert_eq!(app.screen(), Screen::Home);
        app.state.data = Data::Open;
        assert_eq!(
            app.act(Action::Open(Screen::Modules), 0),
            vec![Effect::ReadModules]
        );
    }
    #[test]
    fn toggle_and_confirmed_uninstall_keep_the_selected_id_across_refresh() {
        let mut app = app();
        app.act(Action::ModuleOpen(1), 0);
        app.set_modules(Ok(vec![row("two"), row("one")]), vec![Manager::Magisk]);
        assert_eq!(
            app.act(Action::ModuleToggle, 0),
            vec![Effect::ModuleSwitch("two".into(), false)]
        );
        assert!(app.confirmed(Confirm::DeleteModule, 0).is_empty());
        assert!(app.act(Action::ModuleRemove, 0).is_empty());
        assert_eq!(
            app.confirmed(Confirm::DeleteModule, 0),
            vec![Effect::ModuleRemove("two".into(), true)]
        );
        let mut removing = row("two");
        removing.removing = true;
        app.set_modules(Ok(vec![removing]), vec![Manager::Magisk]);
        assert_eq!(
            app.act(Action::ModuleRemove, 0),
            vec![Effect::ModuleRemove("two".into(), false)]
        );
        app.set_modules(Ok(vec![]), vec![]);
        assert!(app.act(Action::ModuleToggle, 0).is_empty());
    }
    #[test]
    fn picker_selects_modules_without_starting_the_rom_installer() {
        let mut app = app();
        assert_eq!(
            app.act(Action::ModulePick, 0),
            vec![Effect::ReadDir("/sdcard".into())]
        );
        app.state.files.entries = Ok(vec![FileRow {
            name: "module.ZIP".into(),
            kind: FileKind::File,
            size: 42,
            modified: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
        }]);
        assert!(app.held_entry(0).is_empty());
        assert_eq!(app.screen(), Screen::Files);
        assert_eq!(app.act(Action::OpenEntry(0), 0), vec![Effect::ReadModules]);
        assert_eq!(app.screen(), Screen::ModuleInstall);
        assert!(!app.state.module_selecting);
        assert_eq!(app.state.install, Install::Idle);
        assert_eq!(
            app.state.module_job.as_ref().unwrap().path,
            "/sdcard/module.ZIP"
        );
        app.act(Action::Back, 0);
        assert_eq!(app.screen(), Screen::Modules);
    }
    #[test]
    fn picker_can_be_cancelled_from_a_subfolder_and_rejects_non_zip() {
        let mut app = app();
        app.act(Action::ModulePick, 0);
        app.state.files.path = "/sdcard/Download".into();
        app.state.files.entries = Ok(vec![FileRow {
            name: "Magisk.apk".into(),
            kind: FileKind::File,
            size: 42,
            modified: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
        }]);
        assert!(app.act(Action::OpenEntry(0), 0).is_empty());
        assert_eq!(app.screen(), Screen::Files);
        app.act(Action::ModuleCancel, 0);
        assert_eq!(app.screen(), Screen::Modules);
        assert!(!app.state.module_selecting);
    }
    #[test]
    fn installation_requires_an_explicit_manager_and_cannot_be_left_while_running() {
        let mut app = app();
        app.set_modules(Ok(vec![]), vec![Manager::Magisk, Manager::KernelSu]);
        // A fresh selection with multiple installed managers has no implicit fallback.
        app.state.module_manager = None;
        app.module_package("/sdcard/a ; b.zip".into());
        assert!(app.confirmed(Confirm::InstallModule, 0).is_empty());
        app.act(Action::ModuleManager(Manager::KernelSu), 0);
        assert_eq!(
            app.confirmed(Confirm::InstallModule, 0),
            vec![Effect::ModuleInstall {
                path: "/sdcard/a ; b.zip".into(),
                manager: Manager::KernelSu
            }]
        );
        assert!(app.confirmed(Confirm::InstallModule, 0).is_empty());
        app.act(Action::Back, 0);
        assert_eq!(app.screen(), Screen::ModuleInstall);
        assert!(app.act(Action::ModulePick, 0).is_empty());
        for k in 0..250 {
            app.module_output(k.to_string());
        }
        assert_eq!(app.state.module_job.as_ref().unwrap().output.len(), 200);
        app.module_ended(Err("installer failed".into()), 0);
        assert!(
            app.state
                .module_job
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .is_err()
        );
        app.act(Action::Back, 0);
        assert_eq!(app.screen(), Screen::Modules);
    }
    #[test]
    fn search_pagination_and_decryption_return_refresh_the_list() {
        let mut app = app();
        app.set_modules(Ok((0..20).map(|k| row(&k.to_string())).collect()), vec![]);
        app.act(Action::ModulePage(1), 0);
        assert_eq!(app.state.module_page, 1);
        app.act(Action::Open(Screen::ModuleSearch), 0);
        for ch in "module 12".chars() {
            app.act(Action::Type(Cap::Char(ch)), 0);
        }
        assert_eq!(app.state.matching_modules(), vec![12]);
        app.act(Action::Type(Cap::Enter), 0);
        assert_eq!(app.screen(), Screen::Modules);
        assert_eq!(app.state.module_page, 0);
        app.act(Action::Open(Screen::ModuleSearch), 0);
        app.act(Action::ClearSearch, 0);
        assert_eq!(app.state.matching_modules().len(), 20);
        app.act(Action::Back, 0);
        app.state.data = Data::Closed;
        app.open(Screen::Decrypt);
        app.state.data = Data::Open;
        assert_eq!(app.act(Action::Back, 0), vec![Effect::ReadModules]);
    }

    #[test]
    fn paging_modules_discards_the_previous_pages_pressed_row() {
        let (f, i) = (fonts(), info());
        let (w, h, ppd) = (1220, 2712, 3.0);
        for count in [7, 13, 20] {
            let mut app = App::new(Screen::Modules, w, h, ppd);
            app.state.data = Data::Open;
            app.set_modules(
                Ok((0..count).map(|k| row(&k.to_string())).collect()),
                vec![Manager::KernelSu],
            );
            let mut screen = Canvas::new(w, h);
            let last = (count - 1) / 6;
            let actions = std::iter::repeat_n(1, last).chain(std::iter::repeat_n(-1, last));
            for (step, direction) in actions.enumerate() {
                let now = 1000 + step as u64 * 1000;
                app.frame(&f, &i);
                app.top_mut().1 = app.max_scroll();
                app.refresh();
                app.compose(&mut screen, &f, &i, "12:00", now);
                let (x, y) = spot(&mut app, &f, &i, Action::ModulePage(direction));
                assert!((0.0..h as f32).contains(&y), "the pager is visible");
                app.touch(Touch::Down(0, x, y), &f, now);
                let held = now + ROW_PRESS_DELAY_MS + 60;
                app.compose(&mut screen, &f, &i, "12:00", held);
                assert!(
                    app.row_art.is_some(),
                    "the old pager showed its pressed state"
                );
                let page = app.state.module_page;
                app.touch(Touch::Up(0), &f, held);
                assert_eq!(
                    app.state.module_page,
                    page.saturating_add_signed(direction as isize)
                );
                app.compose(&mut screen, &f, &i, "12:00", held + 1);
                assert!(
                    app.row_press.is_none(),
                    "the old pager's animation does not follow the new page"
                );
                assert!(app.row_art.is_none());
                assert_eq!(app.top().1, 0.0);
                assert_eq!(app.screen(), Screen::Modules);
            }
        }
    }

    #[test]
    fn apatch_modules_can_be_managed_but_install_is_not_offered() {
        let (f, i) = (fonts(), info());
        let mut app = app();
        app.set_modules(Ok(vec![row("apm")]), vec![Manager::APatch]);
        assert_eq!(app.state.module_manager, Some(Manager::APatch));
        app.act(Action::ModuleOpen(0), 0);
        assert_eq!(
            app.act(Action::ModuleToggle, 0),
            vec![Effect::ModuleSwitch("apm".into(), false)]
        );
        app.act(Action::ModuleRemove, 0);
        assert_eq!(
            app.confirmed(Confirm::DeleteModule, 0),
            vec![Effect::ModuleRemove("apm".into(), true)]
        );
        app.module_package("/sdcard/apm.zip".into());
        assert!(
            !app.frame(&f, &i)
                .hits
                .iter()
                .any(|h| h.action == Action::Confirm(Confirm::InstallModule))
        );
        assert!(app.confirmed(Confirm::InstallModule, 0).is_empty());
        assert!(!app.state.module_job.as_ref().unwrap().running);
        assert!(app.toast.as_ref().unwrap().0.contains("APatch"));
    }
    #[test]
    fn selecting_apatch_does_not_fall_back_to_a_different_manager() {
        let (f, i) = (fonts(), info());
        let mut app = app();
        app.set_modules(Ok(vec![]), vec![Manager::Magisk, Manager::APatch]);
        app.module_package("/sdcard/apm.zip".into());
        app.act(Action::ModuleManager(Manager::APatch), 0);
        assert!(app.confirmed(Confirm::InstallModule, 0).is_empty());
        assert!(
            !app.frame(&f, &i)
                .hits
                .iter()
                .any(|h| h.action == Action::Confirm(Confirm::InstallModule))
        );
        app.act(Action::ModuleManager(Manager::Magisk), 0);
        assert!(
            app.frame(&f, &i)
                .hits
                .iter()
                .any(|h| h.action == Action::Confirm(Confirm::InstallModule))
        );
        assert_eq!(
            app.confirmed(Confirm::InstallModule, 0),
            vec![Effect::ModuleInstall {
                path: "/sdcard/apm.zip".into(),
                manager: Manager::Magisk
            }]
        );
    }
}
