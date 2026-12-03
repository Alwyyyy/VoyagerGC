use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameSource {
    Steam,
    Epic,
    Ea,
    Manual,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaunchMode {
    /// Turns off physical PC monitors while streaming on an isolated virtual display.
    PrivateMonitorOff,
    /// Keeps the PC usable by others via per-window capture and per-process audio isolation.
    GhostBackground,
    /// Direct desktop fallback when needed.
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub target_fps: u32,
    pub max_bitrate_kbps: u32,
    pub default_mode: LaunchMode,
    pub terminate_on_pause: bool,
}

impl Default for GameProfile {
    fn default() -> Self {
        Self {
            target_fps: 60,
            max_bitrate_kbps: 10_000,
            default_mode: LaunchMode::PrivateMonitorOff,
            terminate_on_pause: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: Uuid,
    pub title: String,
    pub source: GameSource,
    pub app_id: Option<String>,
    pub launch_target: String,
    pub working_dir: Option<String>,
    pub executable_hint: Option<String>,
    pub cover_path: Option<String>,
    pub profile: GameProfile,
}

const PAGE_BYTES: usize = 1024;
const MAX_PAGES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPage {
    pub transfer: Uuid,
    pub index: u16,
    pub total: u16,
    pub bytes: Vec<u8>,
}

impl LibraryPage {
    pub fn paginate(games: &[GameEntry]) -> Result<Vec<Self>, LibraryPageError> {
        let bytes = serde_json::to_vec(games)?;
        let total = bytes.len().div_ceil(PAGE_BYTES);
        if total > MAX_PAGES {
            return Err(LibraryPageError::TooLarge);
        }
        let transfer = Uuid::new_v4();
        Ok(bytes
            .chunks(PAGE_BYTES)
            .enumerate()
            .map(|(index, bytes)| Self {
                transfer,
                index: index as u16,
                total: total as u16,
                bytes: bytes.to_vec(),
            })
            .collect())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryPageError {
    #[error("library exceeds transfer size limit")]
    TooLarge,
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Default)]
pub struct LibraryAssembler {
    transfer: Option<Uuid>,
    pages: Vec<Option<Vec<u8>>>,
    received: usize,
}

impl LibraryAssembler {
    pub fn push(&mut self, page: LibraryPage) -> Option<Vec<GameEntry>> {
        let index = usize::from(page.index);
        let total = usize::from(page.total);
        if total > MAX_PAGES
            || index >= total
            || page.bytes.is_empty()
            || page.bytes.len() > PAGE_BYTES
            || (index + 1 < total && page.bytes.len() != PAGE_BYTES)
        {
            return None;
        }
        if self.transfer != Some(page.transfer) {
            self.transfer = Some(page.transfer);
            self.pages = vec![None; total];
            self.received = 0;
        }
        if self.pages.len() != total || self.pages[index].is_some() {
            return None;
        }
        self.pages[index] = Some(page.bytes);
        self.received += 1;
        if self.received != total {
            return None;
        }
        let bytes: Vec<u8> = std::mem::take(&mut self.pages)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        serde_json::from_slice(&bytes).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_a_large_library_with_reordered_and_duplicate_pages() {
        let games: Vec<_> = (0..400)
            .map(|_| GameEntry {
                id: Uuid::new_v4(),
                title: "Voyager example".into(),
                source: GameSource::Manual,
                app_id: None,
                launch_target: "C:/Games/Sample/game.exe".into(),
                working_dir: None,
                executable_hint: None,
                cover_path: None,
                profile: GameProfile::default(),
            })
            .collect();
        assert!(serde_json::to_vec(&games).unwrap().len() > 65_507);
        let pages = LibraryPage::paginate(&games).unwrap();
        let mut incoming = LibraryAssembler::default();
        assert!(incoming.push(pages.last().unwrap().clone()).is_none());
        let received = pages
            .into_iter()
            .rev()
            .find_map(|page| incoming.push(page))
            .unwrap();
        assert_eq!(received, games);
    }
}
