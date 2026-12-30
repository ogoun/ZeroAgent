//! Вытесненные страницы SSE живут до закрытия сеанса. Временный файл
//! не содержит открытого текста. Номера и смещения страниц хранятся в памяти.
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::dialog::Item;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};

struct Page {
    first: u64,
    offset: u64,
    size: usize,
}

pub(super) struct Archive {
    file: File,
    key: LessSafeKey,
    pages: Vec<Page>,
}

fn invalid() -> io::Error {
    io::Error::other("страница истории недоступна")
}

// Новый случайный ключ на файл. Первый номер в странице строго возрастает.
// После ошибки записи этот файл больше не дополняется.
fn nonce(first: u64) -> Nonce {
    let mut bytes = [0; 12];
    bytes[4..].copy_from_slice(&first.to_be_bytes());
    Nonce::assume_unique_for_key(bytes)
}

impl Archive {
    pub fn create(home: &Path) -> io::Result<Self> {
        let path = za_core::paths::private_home_dir(home, "ui-replay")?.join(super::token()?);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x04000000;
            options
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        #[cfg(not(windows))]
        std::fs::remove_file(path)?;
        let key = UnboundKey::new(&CHACHA20_POLY1305, &super::random()?).map_err(|_| invalid())?;
        Ok(Self {
            file,
            key: LessSafeKey::new(key),
            pages: vec![],
        })
    }

    pub fn append(&mut self, items: &[Item]) -> io::Result<()> {
        let first = items.first().ok_or_else(invalid)?.id;
        if self.pages.last().is_some_and(|p| first <= p.first) {
            return Err(invalid());
        }
        let mut bytes = serde_json::to_vec(items)?;
        self.key
            .seal_in_place_append_tag(nonce(first), Aad::empty(), &mut bytes)
            .map_err(|_| invalid())?;
        let offset = self.file.seek(SeekFrom::End(0))?;
        self.file.write_all(&bytes)?;
        self.pages.push(Page {
            first,
            offset,
            size: bytes.len(),
        });
        Ok(())
    }

    pub fn read(&mut self, wanted: u64) -> io::Result<VecDeque<Item>> {
        let index = self.pages.partition_point(|p| p.first <= wanted);
        let page = self
            .pages
            .get(index.checked_sub(1).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        self.file.seek(SeekFrom::Start(page.offset))?;
        let mut bytes = vec![0; page.size];
        self.file.read_exact(&mut bytes)?;
        let raw = self
            .key
            .open_in_place(nonce(page.first), Aad::empty(), &mut bytes)
            .map_err(|_| invalid())?;
        let mut items: VecDeque<Item> = serde_json::from_slice(raw)?;
        let skip = usize::try_from(wanted - page.first).map_err(|_| invalid())?;
        if items.get(skip).is_none_or(|item| item.id != wanted) {
            return Err(invalid());
        }
        items.drain(..skip);
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_pages_reject_corruption_and_are_removed() {
        let dir = std::env::temp_dir().join(super::super::token().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let mut a = Archive::create(&dir).unwrap();
        let text = "sample input for replay";
        let items = [Item {
            id: 1,
            kind: "note".into(),
            text: text.into(),
            recall: None,
            since: None,
        }];
        a.append(&items).unwrap();
        assert_eq!(a.read(1).unwrap()[0].text, text);
        assert!(a.append(&items).is_err());
        let mut bytes = vec![];
        a.file.rewind().unwrap();
        a.file.read_to_end(&mut bytes).unwrap();
        assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
        bytes[0] ^= 1;
        a.file.rewind().unwrap();
        a.file.write_all(&bytes).unwrap();
        assert!(a.read(1).is_err());
        drop(a);
        std::fs::remove_dir(dir.join("ui-replay")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
