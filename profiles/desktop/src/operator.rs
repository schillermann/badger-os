//! Trusted-Path System Operator Console declarative UI card (`TaskKind::OperatorConsole`).
//!
//! Renders a compact, zero-heap ADR-001 [`UiTree`] inside the desktop workspace allowing the
//! Device Owner to unlock user administration via Trusted Path (`SecureAttentionKey` + Owner
//! Passphrase), inspect registered accounts, create new users (with isolated encrypted realms),
//! and delete non-owner users (with crypto-shredding) — without `root` or `sudo` (`R1`, `R11`).

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{AppInput, KeyHint, ShortcutSheet, UiFault, UiNode, UiText, UiTree};
use badger_privacy::{AuthFault, UserId};
use badger_workspace::TaskId;

use crate::accounts::{
    AccountName, AccountNameBuffer, AccountRegistry, PassphraseBuffer, MAX_DESKTOP_ACCOUNTS,
};

const ACTION_UNLOCK: u16 = 1;
const ACTION_CLEAR_LOCK: u16 = 2;
const ACTION_OPEN_CREATE: u16 = 10;
const ACTION_DELETE_SELECTED: u16 = 11;
const ACTION_LOCK_CONSOLE: u16 = 12;
const ACTION_FOCUS_NAME: u16 = 20;
const ACTION_FOCUS_PASS: u16 = 21;
const ACTION_SUBMIT_CREATE: u16 = 22;
const ACTION_CANCEL_CREATE: u16 = 23;
const ACTION_SELECT_USER_BASE: u16 = 100;

/// Typed privileged administration request emitted by [`OperatorConsoleApp`] to
/// [`crate::GatedDesktop`] so linear [`badger_privacy::UserAdminCap`] and
/// [`badger_storage::PersistentRealmVault`] stay strictly inside the trusted desktop boundary.
pub(crate) enum OperatorRequest {
    Unlock(PassphraseBuffer),
    UnlockDemo,
    Lock,
    CreateUser {
        name: AccountName,
        passphrase: PassphraseBuffer,
    },
    DeleteUser(UserId),
}

/// Typed validation/execution notice displayed inside the Operator Console card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OperatorNotice {
    #[default]
    None,
    Unlocked,
    InvalidOwnerPassword,
    LockedOut,
    UserCreated,
    UserDeleted,
    EmptyName,
    EmptyPassword,
    DuplicateName,
    TableFull,
    CannotDeleteOwner,
    CannotDeleteActiveUser,
    StorageError,
}

impl OperatorNotice {
    /// Localized status text for `lang`, or `None` when silent.
    #[must_use]
    pub fn label(self, lang: LanguageTag) -> Option<&'static str> {
        let pair = match self {
            Self::None => return None,
            Self::Unlocked => (
                "TRUSTED PATH ACTIVE - ZERO ACCESS TO OTHER USER REALMS",
                "TRUSTED PATH AKTIV - KEIN ZUGRIFF AUF FREMDE REALMS",
            ),
            Self::InvalidOwnerPassword => (
                "INVALID DEVICE OWNER PASSWORD",
                "FALSCHES DEVICE-OWNER-PASSWORT",
            ),
            Self::LockedOut => (
                "LOCKED OUT - TOO MANY FAILED ATTEMPTS",
                "GESPERRT - ZU VIELE FEHLVERSUCHE",
            ),
            Self::UserCreated => (
                "USER AND ENCRYPTED REALM CREATED",
                "BENUTZER UND VERSCHLÜSSELTES REALM ANGELEGT",
            ),
            Self::UserDeleted => (
                "USER DELETED AND REALM CRYPTO-SHREDDED",
                "BENUTZER GELÖSCHT UND REALM CRYPTO-SHREDDED",
            ),
            Self::EmptyName => (
                "ENTER A VALID USER NAME",
                "BITTE GÜLTIGEN BENUTZERNAMEN EINGEBEN",
            ),
            Self::EmptyPassword => (
                "ENTER A PASSWORD FOR THE NEW USER",
                "BITTE EIN PASSWORT EINGEBEN",
            ),
            Self::DuplicateName => ("USER NAME ALREADY EXISTS", "BENUTZERNAME EXISTIERT BEREITS"),
            Self::TableFull => (
                "USER ACCOUNT LIMIT REACHED (8)",
                "MAXIMALE BENUTZERANZAHL ERREICHT (8)",
            ),
            Self::CannotDeleteOwner => (
                "DEVICE OWNER CANNOT BE DELETED",
                "DEVICE OWNER KANN NICHT GELÖSCHT WERDEN",
            ),
            Self::CannotDeleteActiveUser => (
                "CANNOT DELETE CURRENTLY SIGNED-IN USER",
                "AKTIV ANGEMELDETER BENUTZER KANN NICHT GELÖSCHT WERDEN",
            ),
            Self::StorageError => (
                "STORAGE ERROR PERSISTING ACCOUNT CHANGES",
                "SPEICHERFEHLER BEIM AKTUALISIEREN DER KONTEN",
            ),
        };
        Some(
            DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, pair.1), pair.0)
                .resolve(lang),
        )
    }
}

/// Immutable value object rendering either plain text or masked bullets into [`UiText`].
#[derive(Clone, Copy)]
enum FieldPreview<'a> {
    Plain { text: &'a str, focused: bool },
    Masked { len: usize, focused: bool },
}

impl<'a> FieldPreview<'a> {
    const fn plain(text: &'a str, focused: bool) -> Self {
        Self::Plain { text, focused }
    }

    const fn masked(len: usize, focused: bool) -> Self {
        Self::Masked { len, focused }
    }

    fn into_ui_text(self) -> UiText {
        let mut buf = [0u8; 40];
        let (len, focused) = match self {
            Self::Masked { len, focused } => {
                let stars = len.min(buf.len() - 2);
                buf[..stars].fill(b'*');
                (stars, focused)
            }
            Self::Plain { text, focused } => {
                let src = text.as_bytes();
                let n = src.len().min(buf.len() - 2);
                buf[..n].copy_from_slice(&src[..n]);
                (n, focused)
            }
        };
        let end = if focused {
            buf[len] = b'_';
            len + 1
        } else if len == 0 {
            buf[0] = b' ';
            1
        } else {
            len
        };
        let s = core::str::from_utf8(&buf[..end]).unwrap_or("");
        UiText::parse(s).unwrap_or_else(|_| UiText::empty())
    }
}

/// Lightweight read-only snapshot of a registered user rendered inside the Operator Console card
/// (strictly display name, non-zero ID, and owner flag — zero digests or secrets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OperatorUserRow {
    user: UserId,
    name: AccountName,
    is_owner: bool,
}

impl OperatorUserRow {
    fn to_ui_text(self, selected: bool, is_active: bool) -> UiText {
        let mut buf = [0u8; 56];
        let mut pos = 0usize;
        let prefix = if selected { b"> " } else { b"  " };
        buf[pos..pos + 2].copy_from_slice(prefix);
        pos += 2;
        for &b in self.name.as_str().as_bytes() {
            if pos + 20 >= buf.len() {
                break;
            }
            buf[pos] = b;
            pos += 1;
        }
        if self.is_owner {
            let tag = b" [OWNER]";
            buf[pos..pos + tag.len()].copy_from_slice(tag);
            pos += tag.len();
        }
        if is_active {
            let tag = b" *";
            buf[pos..pos + tag.len()].copy_from_slice(tag);
            pos += tag.len();
        }
        let s = core::str::from_utf8(&buf[..pos]).unwrap_or("");
        UiText::parse(s).unwrap_or_else(|_| UiText::empty())
    }
}

/// Explicit Trusted-Path unlock policy for the Operator Console card (`R14`, zero boolean traps).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OperatorAuthMode {
    /// Persistent installation: requires the Device Owner's real passphrase.
    #[default]
    OwnerPassphrase,
    /// Volatile RAM Live-Demo: unlocks via single Trusted-Path confirmation (zero fake password).
    EphemeralLiveDemo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OperatorUserList {
    rows: [Option<OperatorUserRow>; MAX_DESKTOP_ACCOUNTS],
    len: usize,
    active_user: Option<UserId>,
    auth_mode: OperatorAuthMode,
}

impl OperatorUserList {
    pub(crate) const fn empty() -> Self {
        Self {
            rows: [None; MAX_DESKTOP_ACCOUNTS],
            len: 0,
            active_user: None,
            auth_mode: OperatorAuthMode::OwnerPassphrase,
        }
    }

    pub(crate) fn from_registry(
        registry: &AccountRegistry,
        active_user: Option<UserId>,
        auth_mode: OperatorAuthMode,
    ) -> Self {
        let mut rows = [None; MAX_DESKTOP_ACCOUNTS];
        let mut len = 0usize;
        for idx in 0..registry.len() {
            if let Some(entry) = registry.get(idx) {
                rows[len] = Some(OperatorUserRow {
                    user: entry.user(),
                    name: *entry.name(),
                    is_owner: registry.is_owner(entry.user()),
                });
                len += 1;
            }
        }
        Self {
            rows,
            len,
            active_user,
            auth_mode,
        }
    }

    const fn len(&self) -> usize {
        self.len
    }

    const fn auth_mode(&self) -> OperatorAuthMode {
        self.auth_mode
    }

    fn get(&self, idx: usize) -> Option<OperatorUserRow> {
        self.rows.get(idx).copied().flatten()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreateField {
    Name,
    Passphrase,
}

enum OperatorMode {
    Locked {
        passphrase: PassphraseBuffer,
    },
    Overview {
        selected: usize,
    },
    CreateUser {
        field: CreateField,
        name: AccountNameBuffer,
        passphrase: PassphraseBuffer,
    },
}

#[derive(Clone, Copy)]
struct LockedCopy {
    heading: &'static str,
    prompt: &'static str,
    unlock: &'static str,
    clear: &'static str,
    status: &'static str,
}

#[derive(Clone, Copy)]
struct DemoLockedCopy {
    heading: &'static str,
    prompt: &'static str,
    open: &'static str,
    status: &'static str,
}

#[derive(Clone, Copy)]
struct OverviewCopy {
    heading: &'static str,
    add_user: &'static str,
    delete: &'static str,
    lock: &'static str,
    status: &'static str,
}

#[derive(Clone, Copy)]
struct CreateCopy {
    heading: &'static str,
    name: &'static str,
    password: &'static str,
    create: &'static str,
    cancel: &'static str,
    status: &'static str,
}

#[derive(Clone, Copy)]
struct OperatorLocale {
    locked: LockedCopy,
    overview: OverviewCopy,
    create: CreateCopy,
    sheet: ShortcutSheet,
}

const EN_OP_SHEET: [KeyHint; 4] = [
    KeyHint::new("UP / DOWN", "SELECT USER"),
    KeyHint::new("N / + ADD", "NEW USER ACCOUNT"),
    KeyHint::new("DEL / REMOVE", "DELETE USER"),
    KeyHint::new("ESC", "LOCK CONSOLE"),
];

const DE_OP_SHEET: [KeyHint; 4] = [
    KeyHint::new("HOCH / RUNTER", "BENUTZER WÄHLEN"),
    KeyHint::new("N / + NEU", "NEUEN BENUTZER ANLEGEN"),
    KeyHint::new("ENTF / LÖSCHEN", "BENUTZER LÖSCHEN"),
    KeyHint::new("ESC", "KONSOLE SPERREN"),
];

impl OperatorLocale {
    const EN: Self = Self {
        locked: LockedCopy {
            heading: "OPERATOR CONSOLE (TRUSTED PATH)",
            prompt: "ENTER DEVICE OWNER PASSWORD TO MANAGE USERS:",
            unlock: "UNLOCK",
            clear: "CLEAR",
            status: "[ENTER] UNLOCK  [ESC] CLEAR",
        },
        overview: OverviewCopy {
            heading: "OPERATOR CONSOLE - USERS",
            add_user: "+ NEW USER",
            delete: "DELETE USER",
            lock: "LOCK",
            status: "[UP/DN] SELECT  [N] NEW USER  [DEL] DELETE  [ESC] LOCK",
        },
        create: CreateCopy {
            heading: "CREATE NEW USER ACCOUNT",
            name: "NAME:",
            password: "PASSWORD:",
            create: "CREATE USER",
            cancel: "CANCEL",
            status: "[TAB] NEXT FIELD  [ENTER] CREATE  [ESC] CANCEL",
        },
        sheet: ShortcutSheet::new("OPERATOR CONSOLE", &EN_OP_SHEET),
    };

    const DE: Self = Self {
        locked: LockedCopy {
            heading: "OPERATOR-KONSOLE (TRUSTED PATH)",
            prompt: "DEVICE-OWNER-PASSWORT ZUR BENUTZERVERWALTUNG:",
            unlock: "ENTSPERREN",
            clear: "LEEREN",
            status: "[ENTER] ENTSPERREN  [ESC] LEEREN",
        },
        overview: OverviewCopy {
            heading: "OPERATOR-KONSOLE - BENUTZER",
            add_user: "+ NEU",
            delete: "LÖSCHEN",
            lock: "SPERREN",
            status: "[PFEILE] WÄHLEN  [N] NEU  [ENTF] LÖSCHEN  [ESC] SPERREN",
        },
        create: CreateCopy {
            heading: "NEUEN BENUTZER ANLEGEN",
            name: "NAME:",
            password: "PASSWORT:",
            create: "ANLEGEN",
            cancel: "ABBRECHEN",
            status: "[TAB] FELD  [ENTER] ANLEGEN  [ESC] ABBRECHEN",
        },
        sheet: ShortcutSheet::new("OPERATOR-KONSOLE", &DE_OP_SHEET),
    };

    fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }

    fn live_demo_locked(language: LanguageTag) -> DemoLockedCopy {
        const EN_DEMO: DemoLockedCopy = DemoLockedCopy {
            heading: "OPERATOR CONSOLE (LIVE-DEMO)",
            prompt: "VOLATILE RAM SESSION - NO OWNER PASSWORD REQUIRED.",
            open: "OPEN OPERATOR CONSOLE",
            status: "[ENTER] OPEN OPERATOR CONSOLE",
        };
        const DE_DEMO: DemoLockedCopy = DemoLockedCopy {
            heading: "OPERATOR-KONSOLE (LIVE-DEMO)",
            prompt: "FLÜCHTIGE RAM-SITZUNG - KEIN OWNER-PASSWORT NÖTIG.",
            open: "OPERATOR-KONSOLE ÖFFNEN",
            status: "[ENTER] OPERATOR-KONSOLE ÖFFNEN",
        };
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, DE_DEMO), EN_DEMO)
            .resolve(language)
    }
}

/// Stateful declarative UI controller for the Trusted-Path Operator Console card (strictly 5
/// cohesive attributes).
pub(crate) struct OperatorConsoleApp {
    attached: Option<TaskId>,
    users: OperatorUserList,
    mode: OperatorMode,
    notice: OperatorNotice,
    pending: Option<OperatorRequest>,
}

impl OperatorConsoleApp {
    pub(crate) const fn empty() -> Self {
        Self {
            attached: None,
            users: OperatorUserList::empty(),
            mode: OperatorMode::Locked {
                passphrase: PassphraseBuffer::empty(),
            },
            notice: OperatorNotice::None,
            pending: None,
        }
    }

    pub(crate) fn attach(&mut self, task_id: TaskId) {
        self.attached = Some(task_id);
        self.lock_ui();
    }

    pub(crate) fn detach(&mut self, task_id: TaskId) {
        if self.attached == Some(task_id) {
            self.attached = None;
            self.lock_ui();
        }
    }

    pub(crate) const fn owns(&self, task_id: TaskId) -> bool {
        matches!(self.attached, Some(id) if id.raw() == task_id.raw())
    }

    pub(crate) const fn is_open(&self) -> bool {
        self.attached.is_some()
    }

    pub(crate) fn reset(&mut self) {
        self.attached = None;
        self.pending = None;
        self.lock_ui();
    }

    pub(crate) fn lock_ui(&mut self) {
        self.mode = OperatorMode::Locked {
            passphrase: PassphraseBuffer::empty(),
        };
        self.notice = OperatorNotice::None;
    }

    pub(crate) fn sync_users(&mut self, users: OperatorUserList) {
        self.users = users;
        if let OperatorMode::Overview { selected } = &mut self.mode {
            if self.users.len() == 0 {
                *selected = 0;
            } else if *selected >= self.users.len() {
                *selected = self.users.len() - 1;
            }
        }
    }

    pub(crate) fn take_pending(&mut self) -> Option<OperatorRequest> {
        self.pending.take()
    }

    pub(crate) fn apply_unlock_result(&mut self, res: Result<(), AuthFault>) {
        match res {
            Ok(()) => {
                self.mode = OperatorMode::Overview { selected: 0 };
                self.notice = OperatorNotice::Unlocked;
            }
            Err(AuthFault::AuthenticationLocked { .. }) => {
                self.lock_ui();
                self.notice = OperatorNotice::LockedOut;
            }
            Err(_) => {
                self.lock_ui();
                self.notice = OperatorNotice::InvalidOwnerPassword;
            }
        }
    }

    pub(crate) fn apply_operation_notice(&mut self, notice: OperatorNotice, return_to_list: bool) {
        self.notice = notice;
        if return_to_list {
            let sel = self.users.len().saturating_sub(1);
            self.mode = OperatorMode::Overview { selected: sel };
        }
    }

    pub(crate) fn handle_input(&mut self, input: AppInput) -> bool {
        match self.mode {
            OperatorMode::Locked { .. } => self.handle_locked(input),
            OperatorMode::Overview { .. } => self.handle_overview(input),
            OperatorMode::CreateUser { .. } => self.handle_create_user(input),
        }
    }

    fn handle_locked(&mut self, input: AppInput) -> bool {
        let auth_mode = self.users.auth_mode();
        let OperatorMode::Locked { passphrase } = &mut self.mode else {
            return false;
        };
        if auth_mode == OperatorAuthMode::EphemeralLiveDemo {
            return match input {
                AppInput::Enter | AppInput::Action(ACTION_UNLOCK) => {
                    self.pending = Some(OperatorRequest::UnlockDemo);
                    true
                }
                _ => false,
            };
        }
        match input {
            AppInput::Char(ch) => {
                if passphrase.push_ascii(ch) {
                    self.notice = OperatorNotice::None;
                    true
                } else {
                    false
                }
            }
            AppInput::Backspace => passphrase.pop(),
            AppInput::Escape | AppInput::Action(ACTION_CLEAR_LOCK) => {
                let had = !passphrase.is_empty() || self.notice != OperatorNotice::None;
                passphrase.zeroize();
                self.notice = OperatorNotice::None;
                had
            }
            AppInput::Enter | AppInput::Action(ACTION_UNLOCK) => {
                if passphrase.is_empty() {
                    self.notice = OperatorNotice::InvalidOwnerPassword;
                    return true;
                }
                self.pending = Some(OperatorRequest::Unlock(passphrase.take()));
                true
            }
            _ => false,
        }
    }

    fn handle_overview(&mut self, input: AppInput) -> bool {
        let OperatorMode::Overview { selected } = &mut self.mode else {
            return false;
        };
        match input {
            AppInput::ArrowUp => {
                let count = self.users.len();
                if count <= 1 {
                    return false;
                }
                *selected = if *selected == 0 {
                    count - 1
                } else {
                    *selected - 1
                };
                self.notice = OperatorNotice::None;
                true
            }
            AppInput::ArrowDown | AppInput::Tab => {
                let count = self.users.len();
                if count <= 1 {
                    return false;
                }
                *selected = (*selected + 1) % count;
                self.notice = OperatorNotice::None;
                true
            }
            AppInput::Char('n' | 'N') | AppInput::Action(ACTION_OPEN_CREATE) => {
                self.mode = OperatorMode::CreateUser {
                    field: CreateField::Name,
                    name: AccountNameBuffer::empty(),
                    passphrase: PassphraseBuffer::empty(),
                };
                self.notice = OperatorNotice::None;
                true
            }
            AppInput::Delete | AppInput::Action(ACTION_DELETE_SELECTED) => {
                let Some(row) = self.users.get(*selected) else {
                    return false;
                };
                if row.is_owner {
                    self.notice = OperatorNotice::CannotDeleteOwner;
                    return true;
                }
                if self.users.active_user == Some(row.user) {
                    self.notice = OperatorNotice::CannotDeleteActiveUser;
                    return true;
                }
                self.pending = Some(OperatorRequest::DeleteUser(row.user));
                true
            }
            AppInput::Escape | AppInput::Action(ACTION_LOCK_CONSOLE) => {
                self.lock_ui();
                self.pending = Some(OperatorRequest::Lock);
                true
            }
            AppInput::Action(id) if id >= ACTION_SELECT_USER_BASE => {
                let idx = usize::from(id - ACTION_SELECT_USER_BASE);
                if idx < self.users.len() && *selected != idx {
                    *selected = idx;
                    self.notice = OperatorNotice::None;
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn handle_create_user(&mut self, input: AppInput) -> bool {
        let OperatorMode::CreateUser {
            field,
            name,
            passphrase,
        } = &mut self.mode
        else {
            return false;
        };
        match input {
            AppInput::Tab => {
                *field = match *field {
                    CreateField::Name => CreateField::Passphrase,
                    CreateField::Passphrase => CreateField::Name,
                };
                true
            }
            AppInput::Action(ACTION_FOCUS_NAME) => {
                let changed = *field != CreateField::Name;
                *field = CreateField::Name;
                changed
            }
            AppInput::Action(ACTION_FOCUS_PASS) => {
                let changed = *field != CreateField::Passphrase;
                *field = CreateField::Passphrase;
                changed
            }
            AppInput::Char(ch) => {
                let changed = match *field {
                    CreateField::Name => name.push_ascii(ch),
                    CreateField::Passphrase => passphrase.push_ascii(ch),
                };
                if changed {
                    self.notice = OperatorNotice::None;
                }
                changed
            }
            AppInput::Backspace => match *field {
                CreateField::Name => name.pop(),
                CreateField::Passphrase => passphrase.pop(),
            },
            AppInput::Enter => {
                if *field == CreateField::Name {
                    *field = CreateField::Passphrase;
                    return true;
                }
                self.submit_create()
            }
            AppInput::Action(ACTION_SUBMIT_CREATE) => self.submit_create(),
            AppInput::Escape | AppInput::Action(ACTION_CANCEL_CREATE) => {
                let _ = name.clear();
                passphrase.zeroize();
                self.mode = OperatorMode::Overview { selected: 0 };
                self.notice = OperatorNotice::None;
                true
            }
            _ => false,
        }
    }

    fn submit_create(&mut self) -> bool {
        let OperatorMode::CreateUser {
            name, passphrase, ..
        } = &mut self.mode
        else {
            return false;
        };
        let Ok(parsed_name) = name.parse() else {
            self.notice = OperatorNotice::EmptyName;
            return true;
        };
        if passphrase.is_empty() {
            self.notice = OperatorNotice::EmptyPassword;
            return true;
        }
        self.pending = Some(OperatorRequest::CreateUser {
            name: parsed_name,
            passphrase: passphrase.take(),
        });
        true
    }

    pub(crate) fn shortcut_sheet(&self, lang: LanguageTag) -> ShortcutSheet {
        OperatorLocale::for_language(lang).sheet
    }

    pub(crate) fn ui_tree(&self, lang: LanguageTag) -> Result<UiTree, UiFault> {
        let loc = OperatorLocale::for_language(lang);
        let mut tree = UiTree::empty();
        match &self.mode {
            OperatorMode::Locked { passphrase } => {
                let status = match self.users.auth_mode() {
                    OperatorAuthMode::EphemeralLiveDemo => {
                        let c = OperatorLocale::live_demo_locked(lang);
                        tree = tree.with(0, UiNode::heading(c.heading)?)?;
                        tree = tree.with(0, UiNode::text(c.prompt)?)?;
                        tree = tree.with(0, UiNode::action(c.open, ACTION_UNLOCK)?)?;
                        c.status
                    }
                    OperatorAuthMode::OwnerPassphrase => {
                        let c = loc.locked;
                        tree = tree.with(0, UiNode::heading(c.heading)?)?;
                        tree = tree.with(0, UiNode::text(c.prompt)?)?;
                        let masked = FieldPreview::masked(passphrase.len(), true).into_ui_text();
                        tree = tree.with(0, UiNode::input(masked.as_str(), ACTION_UNLOCK)?)?;
                        tree = tree.with(0, UiNode::ActionGrid { columns: 2 })?;
                        tree = tree.with(1, UiNode::action(c.unlock, ACTION_UNLOCK)?)?;
                        tree = tree.with(1, UiNode::action(c.clear, ACTION_CLEAR_LOCK)?)?;
                        c.status
                    }
                };
                if let Some(msg) = self.notice.label(lang) {
                    tree = tree.with(0, UiNode::text(msg)?)?;
                }
                tree = tree.with(0, UiNode::status_bar(status)?)?;
            }
            OperatorMode::Overview { selected } => {
                let c = loc.overview;
                tree = tree.with(0, UiNode::heading(c.heading)?)?;
                for idx in 0..self.users.len() {
                    if let Some(row) = self.users.get(idx) {
                        let label = row
                            .to_ui_text(idx == *selected, self.users.active_user == Some(row.user));
                        tree = tree.with(
                            0,
                            UiNode::action(label.as_str(), ACTION_SELECT_USER_BASE + (idx as u16))?,
                        )?;
                    }
                }
                tree = tree.with(0, UiNode::ActionGrid { columns: 3 })?;
                tree = tree.with(1, UiNode::action(c.add_user, ACTION_OPEN_CREATE)?)?;
                tree = tree.with(1, UiNode::action(c.delete, ACTION_DELETE_SELECTED)?)?;
                tree = tree.with(1, UiNode::action(c.lock, ACTION_LOCK_CONSOLE)?)?;
                if let Some(msg) = self.notice.label(lang) {
                    tree = tree.with(0, UiNode::text(msg)?)?;
                }
                tree = tree.with(0, UiNode::status_bar(c.status)?)?;
            }
            OperatorMode::CreateUser {
                field,
                name,
                passphrase,
            } => {
                let c = loc.create;
                tree = tree.with(0, UiNode::heading(c.heading)?)?;
                tree = tree.with(0, UiNode::text(c.name)?)?;
                let name_display =
                    FieldPreview::plain(name.as_str(), *field == CreateField::Name).into_ui_text();
                tree = tree.with(0, UiNode::input(name_display.as_str(), ACTION_FOCUS_NAME)?)?;
                tree = tree.with(0, UiNode::text(c.password)?)?;
                let pass_display =
                    FieldPreview::masked(passphrase.len(), *field == CreateField::Passphrase)
                        .into_ui_text();
                tree = tree.with(0, UiNode::input(pass_display.as_str(), ACTION_FOCUS_PASS)?)?;
                tree = tree.with(0, UiNode::ActionGrid { columns: 2 })?;
                tree = tree.with(1, UiNode::action(c.create, ACTION_SUBMIT_CREATE)?)?;
                tree = tree.with(1, UiNode::action(c.cancel, ACTION_CANCEL_CREATE)?)?;
                if let Some(msg) = self.notice.label(lang) {
                    tree = tree.with(0, UiNode::text(msg)?)?;
                }
                tree = tree.with(0, UiNode::status_bar(c.status)?)?;
            }
        }
        Ok(tree)
    }
}
