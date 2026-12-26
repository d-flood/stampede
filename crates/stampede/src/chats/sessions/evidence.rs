//! Catalogue reads for an Agent, which consider only what a Scope admits.

use rusqlite::ToSql;

use super::*;

/// A Project this Host has opened at some time.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub id: String,
    pub path: String,
    pub parent: Option<String>,
}

impl Known {
    pub fn repository(&self) -> Option<String> {
        let common = crate::git::common_dir_sync(Path::new(&self.path))?;
        platform::identity(&common).ok()
    }

    pub(crate) fn in_family(&self, family: &str) -> bool {
        if let Some(directory) = family.strip_prefix("folder:") {
            return platform::identity(Path::new(&self.path)).is_ok_and(|found| found == directory);
        }
        family.strip_prefix("git:").is_some_and(|repository| self.repository().as_deref() == Some(repository))
    }

    /// The Project its Sessions are catalogued under: for a worktree, its parent.
    pub fn owner(&self) -> &str {
        self.parent.as_ref().unwrap_or(&self.id)
    }
}

/// The catalogue rows a caller may see: those of `projects`, and of the Drawer if `drawer`, except any under `barred` directories.
#[derive(Clone)]
pub struct Admitted {
    pub projects: Vec<String>,
    pub drawer: bool,
    pub barred: Vec<PathBuf>,
}

/// Where a row falls in the order activity is listed, latest first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Place(pub i64, pub String, pub String, pub String);

impl Place {
    pub fn of(at: i64, key: &SessionKey) -> Self {
        Self(at, key.agent.name().to_owned(), key.store.clone(), key.session_id.clone())
    }
}

/// A Session as the catalogue last saw it.
#[derive(Clone)]
pub struct Past {
    pub key: SessionKey,
    /// The top-level Project it belongs to, or None for the Drawer.
    pub project: Option<String>,
    pub directory: PathBuf,
    pub title: String,
    pub updated_at: i64,
    pub ended: bool,
    /// Whether the catalogue holds its messages as of `updated_at`.
    pub complete: bool,
}

pub struct Match {
    pub session: Past,
    pub excerpt: Option<(String, String)>,
}

/// One message of an earlier Session that matched a search.
pub struct Passage {
    pub key: SessionKey,
    pub who: String,
    pub text: String,
    /// When its Session was last active.
    pub at: i64,
}

/// Rows of both catalogues, preferring the live one's, that meet `condition`. `?1` and `?2` are the admitted Projects and barred directories.
fn rows(db: &Connection, admitted: &Admitted, condition: &str, values: &[&dyn ToSql]) -> io::Result<Vec<Past>> {
    let projects = serde_json::to_string(&admitted.projects.iter().map(String::as_str).chain(admitted.drawer.then_some(DRAWER)).collect::<Vec<_>>())?;
    let barred = serde_json::to_string(&admitted.barred)?;
    let mut query = db.prepare(&format!("WITH catalogue AS (
            SELECT agent, store, session_id, project, directory, title, updated_at, 0 AS ended, snapshot_revision IS revision AS complete FROM main.sessions
            UNION ALL
            SELECT agent, store, session_id, project, directory, title, updated_at, 1, EXISTS (SELECT 1 FROM archive.messages WHERE session = past.id)
            FROM archive.sessions AS past
            WHERE NOT EXISTS (SELECT 1 FROM main.sessions AS live WHERE (live.agent, live.store, live.session_id) = (past.agent, past.store, past.session_id))
        )
        SELECT * FROM catalogue WHERE project IN (SELECT value FROM json_each(?1))
            AND NOT EXISTS (SELECT 1 FROM json_each(?2) WHERE directory = value OR substr(directory, 1, length(value) + 1) = value || '{}')
            AND {condition}", std::path::MAIN_SEPARATOR)).map_err(io::Error::other)?;
    let values: Vec<&dyn ToSql> = [&projects as &dyn ToSql, &barred].into_iter().chain(values.iter().copied()).collect();
    let rows = query.query_map(values.as_slice(), |row| {
        let agent: String = row.get(0)?;
        let project: String = row.get(3)?;
        Ok(Past {
            key: SessionKey {
                agent: Agent::ALL.into_iter().find(|other| other.name() == agent).ok_or(rusqlite::Error::InvalidQuery)?,
                store: row.get(1)?, session_id: row.get(2)?,
            },
            project: (project != DRAWER).then_some(project),
            directory: PathBuf::from(row.get::<_, String>(4)?),
            title: row.get(5)?, updated_at: row.get(6)?, ended: row.get(7)?, complete: row.get(8)?,
        })
    }).map_err(io::Error::other)?;
    rows.collect::<rusqlite::Result<_>>().map_err(io::Error::other)
}

const LISTED: &str = "(agent, store, session_id) IN (SELECT value->>'agent', value->>'store', value->>'sessionId' FROM json_each(?3))";

fn catalogue(dir: &Path) -> io::Result<Connection> {
    let db = read_connection(&dir.join("index.sqlite"))?;
    db.execute("ATTACH DATABASE ? AS archive", [dir.join("archive.sqlite").to_string_lossy()]).map_err(io::Error::other)?;
    Ok(db)
}

impl Sessions {
    async fn reading<T: Send + 'static>(&self, read: impl FnOnce(&Path) -> io::Result<T> + Send + 'static) -> io::Result<T> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || read(&dir)).await.map_err(io::Error::other)?
    }

    /// Every Project this Host has opened, whether or not it's open now.
    pub async fn known(&self) -> io::Result<Vec<Known>> {
        // Wait behind the records of Projects that just opened.
        self.write(|_, _| Ok(())).await?;
        self.reading(|dir| {
            let known = known_projects(&read_connection(&dir.join("archive.sqlite"))?)?;
            Ok(known.into_iter().map(|KnownProject { id, path, parent, .. }| Known { id, path, parent }).collect())
        }).await
    }

    /// The Project whose repository, given by its common directory, an Epic is in.
    pub async fn repository(&self, common_dir: PathBuf) -> io::Result<Option<Known>> {
        self.reading(move |dir| {
            let known = known_projects(&read_connection(&dir.join("archive.sqlite"))?)?;
            Ok(known.into_iter().find(|project| project.parent.is_none() && project.common_dir.as_deref().map(Path::new) == Some(&common_dir))
                .map(|KnownProject { id, path, parent, .. }| Known { id, path, parent }))
        }).await
    }

    /// One Session as the user's History lists it.
    pub async fn listed(&self, key: &SessionKey) -> io::Result<Option<Session>> {
        let key = key.clone();
        self.reading(move |dir| {
            let archive = read_connection(&dir.join("archive.sqlite"))?;
            let known = known_projects(&archive)?;
            let row = |db: &Connection, ended: &str| db.query_row(&format!("SELECT agent, store, session_id, project, title, updated_at, {ended}, directory FROM sessions WHERE agent=? AND store=? AND session_id=?"),
                params![key.agent.name(), key.store, key.session_id], |row| listed(row, &known)).optional().map_err(io::Error::other);
            match row(&read_connection(&dir.join("index.sqlite"))?, "NULL")? {
                Some(session) => Ok(Some(session)),
                None => row(&archive, "ended"),
            }
        }).await
    }

    /// Lists what changed in the Agents' own histories, answering after `within` with the Agents still being read.
    pub async fn catch_up(self: &Arc<Self>, within: std::time::Duration) -> BTreeSet<Agent> {
        let reading = || self.running.lock().unwrap().keys().map(|(agent, _)| *agent).collect::<BTreeSet<_>>();
        let caught_up = async {
            // Rigs and their stores resolve before a refresh counts as running.
            for key in self.rigs().await.unwrap_or_default() { let _ = self.queue(key.0, key.1, None); }
            while !reading().is_empty() { tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
        };
        let _ = tokio::time::timeout(within, caught_up).await;
        reading()
    }

    /// The Agents whose Sessions couldn't all be listed or read.
    pub fn stale(&self) -> BTreeSet<Agent> {
        self.stale.lock().unwrap().iter().map(|(agent, _)| *agent).collect()
    }

    /// Admitted Sessions active from `from` until `until` and after `place` in the listing, but for those of `except`.
    pub async fn active(&self, admitted: Admitted, (from, until): (i64, i64), place: Option<Place>, except: HashSet<SessionKey>, limit: usize) -> io::Result<Vec<Past>> {
        let mut except = except;
        except.extend(self.side_runs.lock().unwrap().iter().cloned());
        self.reading(move |dir| {
            let Place(at, agent, store, id) = place.unwrap_or(Place(i64::MAX, String::new(), String::new(), String::new()));
            rows(&catalogue(dir)?, &admitted, &format!("NOT {LISTED} AND updated_at BETWEEN ?4 AND ?5
                AND (updated_at, agent, store, session_id) < (?6, ?7, ?8, ?9)
                ORDER BY updated_at DESC, agent DESC, store DESC, session_id DESC LIMIT ?10"),
                &[&serde_json::to_string(&except)?, &from, &until, &at, &agent, &store, &id, &(limit as i64)])
        }).await
    }

    /// Those of `keys` that are catalogued and admitted.
    pub async fn admitted(&self, admitted: Admitted, keys: Vec<SessionKey>) -> io::Result<Vec<Past>> {
        let keys: Vec<_> = { let runs = self.side_runs.lock().unwrap(); keys.into_iter().filter(|key| !runs.contains(key)).collect() };
        self.reading(move |dir| rows(&catalogue(dir)?, &admitted, LISTED, &[&serde_json::to_string(&keys)?])).await
    }

    /// Admitted Sessions that match `query`, best first, each with its best message.
    pub async fn find(&self, admitted: Admitted, query: &str, (from, until): (i64, i64), limit: usize) -> io::Result<Vec<Match>> {
        let query = fts_query(query);
        if query.is_empty() { return Ok(Vec::new()); }
        let except = self.side_runs.lock().unwrap().clone();
        self.reading(move |dir| {
            let within: HashMap<_, _> = rows(&catalogue(dir)?, &admitted, &format!("NOT {LISTED} AND updated_at BETWEEN ?4 AND ?5"), &[&serde_json::to_string(&except)?, &from, &until])?
                .into_iter().map(|past| (past.key.clone(), past)).collect();
            let mut found = Vec::new();
            for (file, archived) in [("index.sqlite", false), ("archive.sqlite", true)] {
                let db = read_connection(&dir.join(file))?;
                let admits = |key: &SessionKey| within.get(key).is_some_and(|past| past.ended == archived);
                for (hit, score, message) in search_db(&db, &[], &query, archived, admits)? {
                    let excerpt = message.map(|message| highlighted(&db, &query, message)).transpose()?.map(|(who, text)| (who.clone(), excerpt(who, &text).text));
                    found.push((score, Match { session: within[&hit.session.key].clone(), excerpt }));
                }
            }
            found.sort_by(|(a, one), (b, other)| b.total_cmp(a).then_with(|| other.session.updated_at.cmp(&one.session.updated_at)).then_with(|| one.session.key.cmp(&other.session.key)));
            found.truncate(limit);
            Ok(found.into_iter().map(|(_, found)| found).collect())
        }).await
    }

    /// A page of the messages in `sessions` that match `query`, best first and one for each turn, and whether more follow.
    /// Leaves out turns whose opening message `keeps` refuses, and the first turn of any Session marked as opening with a Handoff.
    pub async fn passages(&self, sessions: Vec<(SessionKey, bool)>, query: &str, keeps: impl Fn(&str) -> bool + Send + 'static, offset: usize, limit: usize) -> io::Result<(Vec<Passage>, bool)> {
        let query = fts_query(query);
        if query.is_empty() || sessions.is_empty() { return Ok((Vec::new(), false)); }
        self.reading(move |dir| {
            let handoffs: HashSet<_> = sessions.iter().filter(|(_, handoff)| *handoff).map(|(key, _)| key.clone()).collect();
            let within = serde_json::to_string(&sessions.iter().map(|(key, _)| key).collect::<Vec<_>>())?;
            let files = [read_connection(&dir.join("index.sqlite"))?, read_connection(&dir.join("archive.sqlite"))?];
            let mut hits = Vec::new();
            let mut live = HashSet::new();
            for (file, db) in files.iter().enumerate() {
                let listed = "(s.agent, s.store, s.session_id) IN (SELECT value->>'agent', value->>'store', value->>'sessionId' FROM json_each(?1))";
                let key = |row: &rusqlite::Row| {
                    let agent: String = row.get(0)?;
                    Ok(SessionKey { agent: Agent::ALL.into_iter().find(|other| other.name() == agent).ok_or(rusqlite::Error::InvalidQuery)?, store: row.get(1)?, session_id: row.get(2)? })
                };
                let mut matching = db.prepare(&format!("SELECT s.agent, s.store, s.session_id, s.updated_at, m.session, m.id, m.item, -bm25(messages_fts)
                    FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid JOIN sessions s ON s.id = m.session WHERE messages_fts MATCH ?2 AND {listed}")).map_err(io::Error::other)?;
                let found = matching.query_map([&within, &query], |row| Ok((key(row)?, row.get::<_, i64>(3)?, (row.get::<_, i64>(4)?, row.get::<_, i64>(5)?, row.get::<_, i64>(6)?), row.get::<_, f64>(7)?))).map_err(io::Error::other)?;
                for hit in found {
                    let (key, at, place, score) = hit.map_err(io::Error::other)?;
                    if !live.contains(&key) { hits.push((file, key, at, place, score)); }
                }
                let mut catalogued = db.prepare(&format!("SELECT s.agent, s.store, s.session_id FROM sessions s WHERE {listed}")).map_err(io::Error::other)?;
                for found in catalogued.query_map([&within], key).map_err(io::Error::other)? { live.insert(found.map_err(io::Error::other)?); }
            }
            hits.sort_by(|a, b| b.4.total_cmp(&a.4).then_with(|| b.2.cmp(&a.2)).then_with(|| a.1.cmp(&b.1)).then_with(|| b.3.2.cmp(&a.3.2)));
            let mut turns = HashSet::new();
            let (mut passages, mut skipped) = (Vec::new(), 0);
            for (file, key, at, (session, message, item), _) in hits {
                let db = &files[file];
                let opening = db.prepare_cached("SELECT item, text, NOT EXISTS (SELECT 1 FROM messages earlier WHERE earlier.session = m.session AND earlier.role = 'user' AND earlier.item < m.item)
                    FROM messages m WHERE session = ? AND role = 'user' AND item <= ? ORDER BY item DESC LIMIT 1").map_err(io::Error::other)?
                    .query_row([session, item], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?))).optional().map_err(io::Error::other)?;
                let Some((turn, text, first)) = opening else { continue };
                if first && handoffs.contains(&key) || !keeps(&text) || !turns.insert((key.clone(), turn)) { continue; }
                if skipped < offset { skipped += 1; continue; }
                if passages.len() == limit { return Ok((passages, true)); }
                let (who, text) = highlighted(db, &query, message)?;
                passages.push(Passage { key, text: excerpt(who.clone(), &text).text, who, at });
            }
            Ok((passages, false))
        }).await
    }
}
