use super::{Credentials, Profile};
use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct OfflineName(String);

impl Default for OfflineName {
    fn default() -> Self {
        Self("Player".into())
    }
}

impl TryFrom<String> for OfflineName {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let name = value.trim();
        if !(3..=16).contains(&name.len())
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err("Use 3–16 letters (A–Z), numbers or underscores.".into());
        }
        Ok(Self(name.into()))
    }
}

pub struct Session {
    pub profile: Profile,
    pub(crate) auth: SessionAuth,
}

pub(crate) enum SessionAuth {
    Offline,
    Microsoft {
        client_id: String,
        minecraft_token: String,
        refresh_token: String,
    },
}

impl Session {
    pub fn offline(name: &OfflineName) -> Self {
        let mut uuid = md5::compute(format!("OfflinePlayer:{}", name.0)).0;
        uuid[6] = (uuid[6] & 0x0f) | 0x30;
        uuid[8] = (uuid[8] & 0x3f) | 0x80;
        Self {
            profile: Profile {
                name: name.0.clone(),
                uuid: hex::encode(uuid),
                xuid: "0".into(),
            },
            auth: SessionAuth::Offline,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<String> {
        match &self.auth {
            SessionAuth::Offline => Vec::new(),
            SessionAuth::Microsoft {
                minecraft_token,
                refresh_token,
                ..
            } => {
                vec![minecraft_token.clone(), refresh_token.clone()]
            }
        }
    }
}

impl TryFrom<Credentials> for Session {
    type Error = anyhow::Error;

    fn try_from(stored: Credentials) -> anyhow::Result<Self> {
        Ok(Self {
            profile: stored.profile.context("Minecraft account missing")?,
            auth: SessionAuth::Microsoft {
                client_id: stored.client_id,
                minecraft_token: stored.minecraft_token,
                refresh_token: stored.refresh_token,
            },
        })
    }
}
