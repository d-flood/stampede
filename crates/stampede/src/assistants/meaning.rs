//! Recall by meaning: finds memories that say something in other words, with a small model on this Host.
//! It is off until the user turns it on, only ever adds to keyword matches, and keeps nothing that can't be made again.

use std::{collections::HashMap, fs::{self, File}, io::{self, Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::{Arc, LazyLock, Mutex, atomic::{AtomicBool, Ordering}}, time::Duration};

use axum::{Json, extract::State, http::StatusCode};
use reqwest::Url;
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use super::{Assistants, integrations::home, memory::{self, Fact}, private_dir};
use crate::{AppState, files::{self, Failure}, release, storage};

const DIR: &str = "meaning";
const WEIGHTS: &str = "model.safetensors";
const VOCABULARY: &str = "tokenizer.json";
const INDEX: &str = "index.sqlite";
/// How many memories are read between looks at whether the user still wants it.
const BATCH: usize = 256;
/// How much of a text counts, as in the model's own encoder.
const TOKENS: usize = 512;
const WORD_CHARS: usize = 100;

const ABSENT: &str = "The model isn't on this Host.";
const REPLACED: &str = "Stampede now uses another model, which isn't on this Host yet.";
const REVIEW: &str = "Stampede now uses another model. Review it, then try again.";

static MODEL: LazyLock<Model> = LazyLock::new(|| {
    let replaced = std::env::var_os("STAMPEDE_MEANING_MODEL").map(|path| fs::read_to_string(path).expect("cannot read STAMPEDE_MEANING_MODEL"));
    let mut model: Model = toml::from_str(replaced.as_deref().unwrap_or(include_str!("../../meaning-model.toml"))).expect("invalid meaning-model.toml");
    model.key = files::hash(format!("{} {}", model.weights, model.vocabulary).as_bytes())[..16].to_owned();
    model
});

/// The one model this Stampede uses, as the user sees it before anything is downloaded.
#[derive(Deserialize, Serialize)]
struct Model {
    /// Names exactly these files, and the folder that holds them and what was made with them.
    #[serde(skip_deserializing)]
    key: String,
    name: String,
    author: String,
    license: String,
    page: String,
    bytes: u64,
    #[serde(skip_serializing)]
    files: String,
    #[serde(skip_serializing)]
    weights: String,
    #[serde(skip_serializing)]
    vocabulary: String,
    #[serde(skip_serializing)]
    asked: f64,
    #[serde(skip_serializing)]
    unasked: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Standing {
    #[default]
    Off,
    Downloading { percent: u8 },
    Indexing { done: usize, total: usize },
    Ready { memories: usize },
    /// The user wants it, but only keywords match for now.
    Unavailable { reason: String },
}

#[derive(Default)]
pub(super) struct Meaning {
    standing: watch::Sender<Standing>,
    /// The user just asked for it, so the model may be downloaded and the index starts over.
    fetch: AtomicBool,
    look: Notify,
}

/// Why a text is compared, which decides how alike a memory must be.
pub(super) enum Reason {
    Search,
    Message,
}

/// How alike in meaning `text` is to those of `facts` that are alike enough. Nothing while it is off or unavailable.
/// The index only ever speaks for a fact at the revision it read.
pub(super) fn alike(dir: &Path, chosen: Option<&str>, facts: &[&Fact], text: &str, reason: Reason) -> HashMap<String, f64> {
    let folder = dir.join(DIR).join(&MODEL.key);
    if chosen != Some(&MODEL.key) || facts.is_empty() || !folder.join(INDEX).exists() { return HashMap::new(); }
    let least = match reason { Reason::Search => MODEL.asked, Reason::Message => MODEL.unasked };
    let read = || -> io::Result<HashMap<String, f64>> {
        let Some(sought) = Engine::open(&folder)?.embed(text)? else { return Ok(HashMap::new()) };
        let vectors = || -> rusqlite::Result<HashMap<String, (i64, Vec<u8>)>> {
            let db = Connection::open_with_flags(folder.join(INDEX), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            db.busy_timeout(Duration::from_secs(1))?;
            db.prepare("SELECT fact, revision, vector FROM vectors")?.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?.collect()
        };
        let vectors = vectors().map_err(io::Error::other)?;
        Ok(facts.iter().filter_map(|fact| {
            let (_, vector) = vectors.get(&fact.id).filter(|(revision, _)| *revision == fact.revision)?;
            let likeness: f64 = floats(vector).zip(&sought).map(|(a, b)| f64::from(a * b)).sum();
            (likeness >= least).then(|| (fact.id.clone(), likeness))
        }).collect())
    };
    read().unwrap_or_else(|error| { eprintln!("cannot recall by meaning: {error}"); HashMap::new() })
}

fn floats(bytes: &[u8]) -> impl Iterator<Item = f32> + '_ {
    bytes.as_chunks().0.iter().map(|bytes| f32::from_le_bytes(*bytes))
}

/// A Model2Vec model: a vector for each piece of a word, of which a text's is the average.
/// It reads vectors from disk as needed, so nothing stays in memory between uses.
struct Engine {
    pieces: HashMap<String, u64>,
    weights: File,
    start: u64,
    width: usize,
}

#[derive(Deserialize)]
struct Tokenizer {
    model: WordPiece,
}

#[derive(Deserialize)]
struct WordPiece {
    vocab: HashMap<String, u64>,
}

#[derive(Deserialize)]
struct Header {
    embeddings: Tensor,
}

#[derive(Deserialize)]
struct Tensor {
    dtype: String,
    shape: [u64; 2],
    data_offsets: [u64; 2],
}

impl Engine {
    fn open(folder: &Path) -> io::Result<Self> {
        let damaged = || io::Error::new(io::ErrorKind::InvalidData, "the model's files are damaged");
        let tokenizer: Tokenizer = serde_json::from_slice(&fs::read(folder.join(VOCABULARY))?).map_err(|_| damaged())?;
        let mut weights = File::open(folder.join(WEIGHTS))?;
        let mut size = [0; 8];
        weights.read_exact(&mut size).map_err(|_| damaged())?;
        let size = u64::from_le_bytes(size);
        let mut header = Vec::new();
        (&weights).take(size.min(1 << 20)).read_to_end(&mut header)?;
        let Header { embeddings: Tensor { dtype, shape: [rows, width], data_offsets: [from, to] } } = serde_json::from_slice(&header).map_err(|_| damaged())?;
        let whole = dtype == "F32" && width > 0 && to.checked_sub(from) == rows.checked_mul(width).and_then(|count| count.checked_mul(4))
            && weights.metadata()?.len() == 8 + size + to && tokenizer.model.vocab.values().all(|id| *id < rows);
        if !whole { return Err(damaged()); }
        Ok(Self { pieces: tokenizer.model.vocab, weights, start: 8 + size + from, width: width as usize })
    }

    /// The direction of a text's meaning, with length 1, unless the model knows none of its words.
    fn embed(&mut self, text: &str) -> io::Result<Option<Vec<f32>>> {
        let mut sum = vec![0f32; self.width];
        let mut bytes = vec![0; self.width * 4];
        for id in self.tokens(text) {
            self.weights.seek(SeekFrom::Start(self.start + id * bytes.len() as u64))?;
            self.weights.read_exact(&mut bytes)?;
            for (sum, value) in sum.iter_mut().zip(floats(&bytes)) { *sum += value; }
        }
        let length = sum.iter().map(|value| value * value).sum::<f32>().sqrt();
        Ok((length > 0.0).then(|| sum.into_iter().map(|value| value / length).collect()))
    }

    fn tokens(&self, text: &str) -> Vec<u64> {
        let plain: String = text.to_lowercase().nfd().filter(|ch| !is_combining_mark(*ch)).collect();
        let mut tokens = Vec::new();
        for part in plain.split_whitespace().flat_map(|part| part.split_inclusive(|ch: char| !ch.is_alphanumeric())) {
            let mark = part.char_indices().next_back().filter(|(_, ch)| !ch.is_alphanumeric()).map_or(part.len(), |(at, _)| at);
            let (word, mark) = part.split_at(mark);
            for word in [word, mark] { tokens.extend(self.split(word).unwrap_or_default()); }
            if tokens.len() >= TOKENS { break; }
        }
        tokens.truncate(TOKENS);
        tokens
    }

    /// A word as the longest pieces the model knows, or nothing if it doesn't know them all.
    fn split(&self, word: &str) -> Option<Vec<u64>> {
        if word.chars().count() > WORD_CHARS { return None; }
        let (mut found, mut rest, mut lead) = (Vec::new(), word, "");
        while !rest.is_empty() {
            let ends = rest.char_indices().map(|(at, ch)| at + ch.len_utf8()).rev();
            let (id, end) = ends.into_iter().find_map(|end| Some((*self.pieces.get(&format!("{lead}{}", &rest[..end]))?, end)))?;
            found.push(id);
            (rest, lead) = (&rest[end..], "##");
        }
        Some(found)
    }
}

fn unusable(error: io::Error) -> String { format!("The model can't be used: {error}.") }

/// Opens the index, starting over if it can't be read.
fn index(folder: &Path) -> io::Result<Connection> {
    let file = folder.join(INDEX);
    let open = || -> rusqlite::Result<Connection> {
        let db = Connection::open(&file)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS vectors (fact TEXT PRIMARY KEY, revision INTEGER NOT NULL, vector BLOB NOT NULL) WITHOUT ROWID")?;
        Ok(db)
    };
    open().or_else(|_| { fs::remove_file(&file)?; open().map_err(io::Error::other) })
}

/// Drops what the index holds of facts that changed or may no longer be used, then reads a batch of those it lacks.
/// Gives how many it holds, of how many it should.
fn read_batch(db: &Mutex<Connection>, folder: &Path, assistant: &str) -> io::Result<(usize, usize)> {
    let facts = memory::facts(&db.lock().unwrap(), assistant).map_err(io::Error::other)?;
    let usable: HashMap<&str, &Fact> = facts.iter().filter(|fact| !fact.withheld).map(|fact| (fact.id.as_str(), fact)).collect();
    let mut engine = Engine::open(folder)?;
    let mut index = index(folder)?;
    let mut read = || -> rusqlite::Result<usize> {
        let transaction = index.transaction()?;
        let held = transaction.prepare("SELECT fact, revision FROM vectors")?.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<HashMap<_, _>>>()?;
        for (id, revision) in &held {
            if usable.get(id.as_str()).is_none_or(|fact| fact.revision != *revision) { transaction.execute("DELETE FROM vectors WHERE fact = ?", [id])?; }
        }
        let lacking: Vec<_> = usable.values().filter(|fact| held.get(&fact.id) != Some(&fact.revision)).collect();
        for fact in lacking.iter().take(BATCH) {
            // A fact with no words the model knows is kept as an empty vector, which is like nothing.
            let vector = engine.embed(&fact.content).map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?.unwrap_or_default();
            transaction.execute("INSERT INTO vectors(fact, revision, vector) VALUES (?, ?, ?)", params![fact.id, fact.revision, vector.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>()])?;
        }
        transaction.commit()?;
        Ok(usable.len() - lacking.len().saturating_sub(BATCH))
    };
    Ok((read().map_err(io::Error::other)?, usable.len()))
}

impl Assistants {
    pub fn subscribe_meaning(&self) -> watch::Receiver<Standing> {
        self.meaning.standing.subscribe()
    }

    /// The model on offer and how it stands with it, as Devices get it.
    pub fn meaning(&self) -> Value {
        let mut meaning = json!(*self.meaning.standing.borrow());
        meaning["model"] = json!(*MODEL);
        meaning["model"]["folder"] = json!(self.meaning_folder());
        meaning
    }

    fn meaning_folder(&self) -> PathBuf {
        self.dir.join(DIR).join(&MODEL.key)
    }

    /// Checks again what is on this Host, if the user turned it on.
    pub(super) fn look_at_meaning(&self) {
        self.meaning.look.notify_one();
    }

    /// Follows the user's choice and every change to what Home knows or may read. Does nothing while it is off.
    pub(super) fn follow_meaning(self: &Arc<Self>) {
        let assistants = Arc::clone(self);
        let mut changed = self.subscribe();
        tokio::spawn(async move {
            let mut followed = None;
            loop {
                let present = assistants.home().map(|home| (home.meaning, home.taught, home.scope_revision));
                // Home still has its model while it is turned off.
                let away = present.is_none() && assistants.disabled().iter().any(|assistant| assistant.project.is_none());
                if !away && followed.as_ref() != Some(&present) {
                    followed = Some(present);
                    assistants.tend_meaning().await;
                }
                tokio::select! {
                    changed = changed.changed() => if changed.is_err() { break },
                    () = assistants.meaning.look.notified() => followed = None,
                }
            }
        });
    }

    async fn tend_meaning(&self) {
        let fetch = self.meaning.fetch.swap(false, Ordering::Relaxed);
        let chosen = self.home().and_then(|home| Some((home.id, home.meaning?)));
        let standing = match chosen {
            Some((home, key)) if key == MODEL.key => match self.prepare_meaning(&home, fetch).await {
                Ok(Some(memories)) => Standing::Ready { memories },
                Ok(None) => return,
                Err(reason) => Standing::Unavailable { reason },
            },
            other => {
                if let Err(error) = fs::remove_dir_all(self.dir.join(DIR)) && error.kind() != io::ErrorKind::NotFound { eprintln!("cannot remove the model for recall by meaning: {error}"); }
                if other.is_some() { Standing::Unavailable { reason: REPLACED.to_owned() } } else { Standing::Off }
            }
        };
        self.stand(standing);
    }

    fn stand(&self, next: Standing) {
        self.meaning.standing.send_if_modified(|standing| {
            let changed = *standing != next;
            *standing = next;
            changed
        });
    }

    /// Brings the model and its index up to date and gives how many memories that covers, or nothing if the user turned it off meanwhile.
    async fn prepare_meaning(&self, home: &str, fetch: bool) -> Result<Option<usize>, String> {
        let folder = self.meaning_folder();
        let usable = |folder: PathBuf| async { tokio::task::spawn_blocking(move || Engine::open(&folder).map(drop)).await.map_err(io::Error::other).flatten() };
        if let Err(error) = usable(folder.clone()).await {
            if !fetch { return Err(if error.kind() == io::ErrorKind::NotFound { ABSENT.to_owned() } else { unusable(error) }); }
            let mut changed = self.subscribe();
            tokio::select! {
                downloaded = self.download_model(&folder) => downloaded?,
                _ = changed.wait_for(|assistants| assistants.iter().all(|assistant| assistant.meaning.is_none())) => return Ok(None),
            }
            usable(folder.clone()).await.map_err(unusable)?;
        }
        if fetch { let _ = fs::remove_file(folder.join(INDEX)); }
        loop {
            if self.home().is_none_or(|home| home.meaning.is_none()) { return Ok(None); }
            let (db, folder, home) = (Arc::clone(&self.db), folder.clone(), home.to_owned());
            let (done, total) = tokio::task::spawn_blocking(move || read_batch(&db, &folder, &home)).await.map_err(io::Error::other).flatten().map_err(|error| format!("Home's memories couldn't be read by meaning: {error}."))?;
            if done == total { return Ok(Some(total)); }
            self.stand(Standing::Indexing { done, total });
        }
    }

    async fn download_model(&self, folder: &Path) -> Result<(), String> {
        let report = |percent| self.stand(Standing::Downloading { percent });
        report(0);
        private_dir(folder).map_err(|error| error.to_string())?;
        let minimum = self.config.borrow().storage.min_free_gib;
        storage::ensure_space(folder, MODEL.bytes, minimum).map_err(|error| error.to_string())?;
        let files = Url::parse(&MODEL.files).map_err(|error| error.to_string())?;
        let client = release::downloader()?;
        for (name, sha256) in [(VOCABULARY, &MODEL.vocabulary), (WEIGHTS, &MODEL.weights)] {
            let bytes = release::fetch_reporting(&client, &files, name, |percent| if name == WEIGHTS { report(percent) }).await.map_err(|error| format!("The download failed: {error}."))?;
            if crate::files::hash(&bytes) != *sha256 { return Err("The download isn't the model Stampede expects, so it was thrown away.".to_owned()); }
            let place = || {
                let mut staged = tempfile::NamedTempFile::new_in(folder)?;
                io::Write::write_all(&mut staged, &bytes)?;
                staged.persist(folder.join(name)).map(drop).map_err(io::Error::from)
            };
            place().map_err(|error| format!("The model couldn't be stored: {error}."))?;
        }
        Ok(())
    }
}

/// The `key` of the model the user saw and wants, or none to turn it off, which removes the model and its index.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    model: Option<String>,
}

pub async fn choose(State(state): State<AppState>, Json(choice): Json<Choice>) -> Result<StatusCode, Failure> {
    let home = home(&state)?;
    if choice.model.as_ref().is_some_and(|model| *model != MODEL.key) { return Err((StatusCode::CONFLICT, REVIEW.to_owned())); }
    let assistants = &state.assistants;
    assistants.meaning.fetch.store(choice.model.is_some(), Ordering::Relaxed);
    assistants.write(move |db| db.execute("UPDATE assistants SET meaning = ? WHERE id = ?", params![choice.model, home])).await.map_err(files::failure)?;
    assistants.look_at_meaning();
    Ok(StatusCode::NO_CONTENT)
}
