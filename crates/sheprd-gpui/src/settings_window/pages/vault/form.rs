//! The inline form that adds a secret or edits one: name (the writer's
//! key rule), label, note, a masked value, scope, and default destination.
//! The value input is cleared the moment Save reads it.
// i18n: migrated

use super::{SettingsWindow, ui};
use crate::{
    i18n::fl,
    search_input::SearchInput,
    vault::{Busy, DesktopVault, ScopeChoice},
};
use gpui::{prelude::*, *};
use secrecy::SecretString;
use sheprd_credentials::vault::{
    CredentialOrigin, Entry, NewEntry, Scope, SyncMode, validate_label, validate_name,
    validate_note,
};

/// What the form holds while it shows.
pub(in crate::settings_window) struct Form {
    /// The entry being edited, by name; `None` adds one.
    editing: Option<String>,
    name: Entity<SearchInput>,
    label: Entity<SearchInput>,
    note: Entity<SearchInput>,
    value: Entity<SearchInput>,
    repositories: Entity<SearchInput>,
    destination: Entity<SearchInput>,
    scope: ScopeChoice,
    /// The entry's original scope and repository text when editing, kept
    /// intact unless the user edits the scope controls.
    original_scope: Option<Scope>,
    original_repositories: String,
    scope_dirty: bool,
    /// Kept from the entry being edited.
    origin: CredentialOrigin,
    sync: SyncMode,
    error: Option<String>,
}

impl Form {
    pub(super) fn new(
        entry: Option<Entry>,
        view: &SettingsWindow,
        window: &mut Window,
        cx: &mut Context<SettingsWindow>,
    ) -> Self {
        let ui_config = view.config.ui.clone();
        let theme = view.theme.clone();
        let mut input = |text: &str, placeholder: String, masked: bool| {
            let input = cx.new(SearchInput::new);
            input.update(cx, |input, cx| {
                input.set_appearance(ui_config.clone(), theme.clone(), cx);
                input.set_placeholder(&placeholder, cx);
                input.set_masked(masked, cx);
                input.set_text_quiet(text, cx);
            });
            input
        };
        let editing = entry.as_ref().map(|entry| entry.name.clone());
        let original_scope = entry.as_ref().map(|entry| entry.scope.clone());
        let entry = entry.unwrap_or_else(|| Entry {
            id: String::new(),
            name: String::new(),
            label: String::new(),
            note: String::new(),
            scope: Default::default(),
            default_destination: None,
            created: 0,
            updated: 0,
            sealed: String::new(),
            origin: CredentialOrigin::User,
            sync: SyncMode::Replicate,
            deliveries: Vec::new(),
        });
        let value_placeholder = if editing.is_some() {
            fl!("settings-vault-form-value-keep")
        } else {
            fl!("settings-vault-form-value-placeholder")
        };
        let name = input(&entry.name, fl!("settings-vault-form-name"), false);
        let original_repositories = entry.scope.repositories.join(", ");
        let form = Self {
            label: input(
                &entry.label,
                fl!("settings-vault-form-label-placeholder"),
                false,
            ),
            note: input(&entry.note, fl!("settings-vault-form-note"), false),
            value: input("", value_placeholder, true),
            repositories: input(
                &original_repositories,
                fl!("settings-vault-form-repositories-placeholder"),
                false,
            ),
            destination: input(
                entry.default_destination.as_deref().unwrap_or_default(),
                fl!("settings-vault-form-destination"),
                false,
            ),
            scope: if editing.is_some() {
                ScopeChoice::of(&entry.scope)
            } else {
                ScopeChoice::default()
            },
            original_scope,
            original_repositories,
            scope_dirty: false,
            origin: entry.origin,
            sync: entry.sync,
            editing,
            error: None,
            name,
        };
        let focus = form.name.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        form
    }
}

impl SettingsWindow {
    /// The open form's name and value inputs.
    #[cfg(test)]
    pub(in crate::settings_window) fn vault_form_inputs_for_tests(
        &self,
    ) -> Option<(Entity<SearchInput>, Entity<SearchInput>)> {
        let form = self.vault.form.as_ref()?;
        Some((form.name.clone(), form.value.clone()))
    }

    pub(super) fn render_vault_form(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let form = self.vault.form.as_ref()?;
        let theme = &self.theme;
        let saving = DesktopVault::get(cx).is_some_and(|vault| vault.busy() == Some(Busy::Saving));
        let title = match &form.editing {
            Some(name) => fl!("settings-vault-form-edit", name = name.clone()),
            None => fl!("settings-vault-form-add"),
        };
        let field = |id: &'static str, label: String, input: &Entity<SearchInput>| {
            ui::row(theme, id, label)
                .stacked()
                .control(div().w_full().min_w(px(240.)).child(input.clone()))
        };
        let view = cx.entity().downgrade();
        let scope = ui::segmented(
            theme,
            "vault-form-scope-choice",
            &[
                (ScopeChoice::AnyComputer, fl!("settings-vault-scope-any")),
                (ScopeChoice::ThisComputer, fl!("settings-vault-scope-this")),
                (
                    ScopeChoice::Repositories,
                    fl!("settings-vault-form-repositories"),
                ),
            ],
            Some(form.scope),
            !saving,
            move |choice, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    if let Some(form) = view.vault.form.as_mut() {
                        form.scope = choice;
                        form.scope_dirty = true;
                        cx.notify();
                    }
                });
            },
        );
        let mut rows = vec![
            ui::row(theme, "vault-form", title),
            field(
                "vault-form-name",
                fl!("settings-vault-form-name"),
                &form.name,
            ),
            field(
                "vault-form-label",
                fl!("settings-vault-form-label"),
                &form.label,
            ),
            field(
                "vault-form-note",
                fl!("settings-vault-form-note"),
                &form.note,
            ),
            field(
                "vault-form-value",
                fl!("settings-vault-form-value"),
                &form.value,
            ),
            ui::row(theme, "vault-form-scope", fl!("settings-vault-form-scope"))
                .stacked()
                .control(scope),
        ];
        if form.scope == ScopeChoice::Repositories {
            rows.push(field(
                "vault-form-repositories",
                fl!("settings-vault-form-repositories"),
                &form.repositories,
            ));
        }
        rows.push(field(
            "vault-form-destination",
            fl!("settings-vault-form-destination"),
            &form.destination,
        ));
        let mut actions = ui::row(theme, "vault-form-actions", String::new())
            .control(
                ui::button(
                    theme,
                    "vault-form-cancel",
                    fl!("settings-vault-cancel"),
                    !saving,
                )
                .when(!saving, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| {
                        this.vault.form = None;
                        cx.notify();
                    }))
                }),
            )
            .control(
                ui::primary_button(
                    theme,
                    "vault-form-save",
                    if saving {
                        fl!("settings-vault-form-saving")
                    } else {
                        fl!("settings-vault-form-save")
                    },
                    !saving,
                )
                .when(!saving, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.save_vault_form(cx)))
                }),
            )
            .last();
        if let Some(error) = &form.error {
            actions = actions
                .description(error.clone())
                .dot(theme.ink(theme.palette[1]));
        }
        rows.push(actions);
        Some(ui::rows_card(theme, rows).mt(px(8.)))
    }

    /// Checks the form and saves it on a worker; the form closes once the
    /// entry is on disk.
    fn save_vault_form(&mut self, cx: &mut Context<Self>) {
        let computer = DesktopVault::get(cx).and_then(|vault| vault.computers(cx).first().cloned());
        let names: Vec<String> = DesktopVault::get(cx)
            .and_then(DesktopVault::snapshot)
            .map(|snapshot| snapshot.entries.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let Some(form) = self.vault.form.as_mut() else {
            return;
        };
        let text = |input: &Entity<SearchInput>, cx: &App| input.read(cx).text().trim().to_owned();
        let name = text(&form.name, cx);
        let label = text(&form.label, cx);
        let note = text(&form.note, cx);
        let destination = text(&form.destination, cx);
        let repositories = text(&form.repositories, cx);
        // The value leaves the input at once, kept or not.
        let raw = form.value.read(cx).text().to_owned();
        form.value.update(cx, |input, cx| input.clear(cx));
        // Saving never overwrites another secret; the backend refuses it
        // too, for a list that changed since it was read.
        let taken = form.editing.as_deref() != Some(name.as_str()) && names.contains(&name);
        let error = if validate_name(&name).is_err() {
            Some(fl!("settings-vault-form-invalid-name"))
        } else if taken {
            Some(fl!(
                "settings-vault-form-duplicate-name",
                name = name.clone()
            ))
        } else if validate_label(&label).is_err() || validate_note(&note).is_err() {
            Some(fl!("settings-vault-form-invalid-text"))
        } else if raw.trim().is_empty() && form.editing.is_none() {
            Some(fl!("settings-vault-form-missing-value"))
        } else if !destination.is_empty()
            && sheprd_credentials::writer::parse_destination(&destination).is_err()
        {
            Some(fl!("settings-vault-form-invalid-destination"))
        } else if computer.is_none() {
            Some(fl!("settings-vault-form-not-read"))
        } else {
            None
        };
        if let Some(error) = error {
            form.error = Some(error);
            cx.notify();
            return;
        }
        form.error = None;
        let scope = if !form.scope_dirty
            && repositories == form.original_repositories.trim()
            && let Some(original) = form.original_scope.clone()
        {
            original
        } else {
            form.scope
                .scope(computer.as_deref().unwrap_or_default(), &repositories)
        };
        let entry = NewEntry {
            name,
            label,
            note,
            scope,
            default_destination: (!destination.is_empty()).then_some(destination),
            origin: form.origin.clone(),
            sync: form.sync.clone(),
        };
        let value = (!raw.trim().is_empty()).then(|| SecretString::from(raw));
        let previous = form.editing.clone();
        let view = cx.entity().downgrade();
        DesktopVault::save(cx, entry, value, previous, move |cx| {
            let _ = view.update(cx, |view, cx| {
                view.vault.form = None;
                cx.notify();
            });
        });
        cx.notify();
    }
}
