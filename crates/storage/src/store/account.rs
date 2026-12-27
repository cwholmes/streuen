use std::collections::BTreeMap;

use crate::account_state::{
    AccountStateEntry, AccountStateLog, AccountStateOp, AccountStateView, ContactRecord,
};
use crate::error::StorageError;
use crate::identity::UserId;
use crate::media::MediaSettings;
use crate::now_ms;

use super::LocalStore;

impl LocalStore {
    pub fn display_name(&self) -> String {
        self.state
            .account_state
            .materialize()
            .display_name
            .unwrap_or_else(|| self.state.display_name.clone())
    }

    pub fn media_settings(&self) -> &MediaSettings {
        &self.state.media_settings
    }

    pub fn update_media_settings(
        &mut self,
        mut settings: MediaSettings,
    ) -> Result<MediaSettings, StorageError> {
        settings.sanitize();
        self.state.media_settings = settings.clone();
        self.save()?;
        Ok(settings)
    }

    /// Update a remote peer's advertised display name. Also updates their DM `ContactRecord`
    /// nickname if they are in our contacts list.
    pub fn update_peer_display_name(
        &mut self,
        user_id: UserId,
        display_name: String,
    ) -> Result<bool, StorageError> {
        let clean = display_name.trim().to_string();
        if clean.is_empty() || &user_id == self.user_id() {
            return Ok(false);
        }

        let changed = self
            .state
            .peer_display_names
            .get(&user_id)
            .is_none_or(|prev| prev != &clean);
        if changed {
            self.state
                .peer_display_names
                .insert(user_id.clone(), clean.clone());
        }

        if let Some(mut contact) = self.account_state_view().contacts.remove(&user_id)
            && contact.nickname != clean
        {
            contact.nickname = clean;
            contact.updated_at_ms = now_ms();
            self.upsert_contact(contact)?;
            return Ok(true);
        }

        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn known_display_names(&self) -> BTreeMap<UserId, String> {
        let mut names = self.state.peer_display_names.clone();
        for (uid, contact) in self.account_state_view().contacts {
            names.insert(uid, contact.nickname);
        }
        names
    }

    pub fn account_state(&self) -> &AccountStateLog {
        &self.state.account_state
    }

    pub fn account_state_view(&self) -> AccountStateView {
        self.state.account_state.materialize()
    }

    pub fn append_account_op(
        &mut self,
        op: AccountStateOp,
    ) -> Result<AccountStateEntry, StorageError> {
        let entry = self
            .state
            .account_state
            .append_local(&self.device_keypair, now_ms(), op)?;
        self.save()?;
        Ok(entry)
    }

    pub fn insert_remote_account_entry(
        &mut self,
        entry: AccountStateEntry,
    ) -> Result<bool, StorageError> {
        let inserted = self
            .state
            .account_state
            .insert_verified(entry, &self.state.identity_chain)?;
        if inserted {
            self.save()?;
        }
        Ok(inserted)
    }

    pub fn upsert_contact(
        &mut self,
        record: ContactRecord,
    ) -> Result<AccountStateEntry, StorageError> {
        self.append_account_op(AccountStateOp::UpsertContact(record))
    }

    pub fn remove_contact(&mut self, user_id: UserId) -> Result<AccountStateEntry, StorageError> {
        self.append_account_op(AccountStateOp::RemoveContact {
            user_id,
            removed_at_ms: now_ms(),
        })
    }

    pub fn set_display_name(&mut self, name: String) -> Result<AccountStateEntry, StorageError> {
        self.state.display_name = name.clone();
        self.append_account_op(AccountStateOp::SetDisplayName {
            name,
            updated_at_ms: now_ms(),
        })
    }
}
