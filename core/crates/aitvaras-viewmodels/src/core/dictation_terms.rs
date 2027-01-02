//! The terms for a dictated message (voice-and-meetings.md, "Terms"): the
//! user's own, Aitvaras's few, and those of the chat and the project that
//! the message is for. Never of another chat.

use std::collections::VecDeque;
use std::path::PathBuf;

use aitvaras_dictation::terms::{Kind, Term, Terms, of_texts};
use aitvaras_model::settings::id;
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::{Store, StoreError, chats, dictation, ops, settings};

use crate::DraftPlace;

/// Names that Aitvaras itself brings into every chat. Not `Claude`, `GitHub`,
/// `Ollama` or `OpenAI`: so short a name is too much like ordinary words ("get
/// up").
const BUILT_IN: &[&str] = &["Aitvaras", "Anthropic"];

/// The last messages say what the chat is about now.
const MESSAGES: u32 = 400;
/// Files nearer to the project's folder come first, and the walk ends here.
const MAX_FILES: usize = 2000;
const DEPTH: usize = 4;
/// What tools put there, not the user.
const NOT_THEIRS: &[&str] = &["build", "dist", "node_modules", "target", "vendor", "venv"];

#[derive(Debug)]
pub(super) struct ChatTerms(pub(super) Store);

impl Terms for ChatTerms {
    fn terms(&self, place: &str) -> Vec<Term> {
        let Ok(place) = serde_json::from_str(place) else {
            return Vec::new();
        };
        // Without them the message comes as it was heard.
        self.0
            .read(|conn| known(conn, &place))
            .map(Known::terms)
            .unwrap_or_default()
    }
}

#[derive(Default)]
struct Known {
    own: Vec<String>,
    texts: Vec<String>,
    project: Option<String>,
    folder: Option<PathBuf>,
}

fn known(conn: &rusqlite::Connection, place: &DraftPlace) -> Result<Known, StoreError> {
    let (chat, project) = match place {
        // A subchat continues its parent's subject, and is restricted if
        // that one is.
        DraftPlace::Chat { id } | DraftPlace::NewSubchat { parent: id } => {
            (id.parse::<ChatId>().ok(), None)
        }
        DraftPlace::NewChat { project } => (None, project.as_ref().and_then(|id| id.parse().ok())),
    };
    let said = match chat {
        Some(chat) => dictation::said(conn, chat, MESSAGES)?,
        None => None,
    };
    let (project, texts) = match said {
        Some((project, texts)) => (Some(project), texts),
        None => (project, Vec::new()),
    };
    let mut known = Known {
        texts,
        own: words(settings::value(conn, id::DICTATION_WORDS, None)?),
        ..Known::default()
    };
    if let Some(project) = project
        && ops::project_is_live(conn, project)?
    {
        let own = settings::value(conn, id::PROJECT_WORDS, Some(project))?;
        known.own.extend(words(own));
        if project != ProjectId::GENERAL {
            known.project = ops::get_project(conn, project)?.map(|project| project.name);
        }
        known.folder = chats::folder(conn, project)?.map(PathBuf::from);
    }
    Ok(known)
}

fn words(value: serde_json::Value) -> Vec<String> {
    serde_json::from_value(value).unwrap_or_default()
}

impl Known {
    /// The user's own first: of two that sound the same, the first counts.
    fn terms(self) -> Vec<Term> {
        let files = self.folder.map(files).unwrap_or_default();
        let of = |texts: &[String]| of_texts(texts.iter().map(String::as_str));
        // For themselves: a folder full of files leaves room for the chat's.
        let (said, files) = (of(&self.texts), of(&files));
        self.own
            .into_iter()
            .map(|text| Term::new(text, Kind::Own))
            .chain(BUILT_IN.iter().map(|&text| Term::new(text, Kind::Name)))
            .chain(self.project.map(Term::named))
            .chain(said)
            .chain(files)
            .collect()
    }
}

/// The names of the files in a project's folder on this device. Follows no
/// links, so it stays in there.
fn files(root: PathBuf) -> Vec<String> {
    let mut names = Vec::new();
    // Of a home folder nothing: those aren't a project's, and the system asks
    // the user about some of its folders.
    if crate::folders::home_from_environment().starts_with(&root) {
        return names;
    }
    let mut folders = VecDeque::from([(root, 1)]);
    while let Some((folder, depth)) = folders.pop_front() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if names.len() == MAX_FILES {
                return names;
            }
            let (Ok(kind), Ok(name)) = (entry.file_type(), entry.file_name().into_string()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if kind.is_file() {
                names.push(name);
            } else if kind.is_dir() && depth < DEPTH && !NOT_THEIRS.contains(&name.as_str()) {
                folders.push_back((entry.path(), depth + 1));
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use aitvaras_model::Mode;
    use aitvaras_store::chats::{ChatStatus, NewChat};
    use aitvaras_store::mirrors::{self, Head, MirrorRow, Proof};
    use aitvaras_store::{StoreConfig, restricted};
    use aitvaras_testkit::{ManualClock, SequentialIds};
    use serde_json::json;

    use super::*;

    struct Desk {
        dir: tempfile::TempDir,
        store: Store,
        project: ProjectId,
        chat: ChatId,
        other: ChatId,
    }

    fn rows(texts: &[&str]) -> Vec<(u64, String)> {
        let row = |text| json!({"row": "assistant", "text": text}).to_string();
        (1..).zip(texts.iter().copied().map(row)).collect()
    }

    /// Two chats in one project; the other one is restricted.
    fn desk() -> Desk {
        let dir = tempfile::tempdir().unwrap();
        let ids = SequentialIds::with_prefix(1);
        let (chat, other) = (ChatId::new(ids.as_ref()), ChatId::new(ids.as_ref()));
        let store = Store::open(StoreConfig {
            path: dir.path().join("db"),
            clock: ManualClock::new(),
            ids,
            readers: 1,
        })
        .unwrap();
        let project = store
            .write_blocking(move |ctx| {
                let project = ctx.create_project("Gardenia")?.id;
                for id in [chat, other] {
                    chats::create(ctx, &NewChat::by_user(id, project, "claude", "Chat"))?;
                }
                let attached = json!({"row": "user", "text": "Look at loadSession.",
                    "attachments": [{"name": "session_store.ts", "id": "hiddenId"}]});
                chats::write_rows(
                    ctx,
                    chat,
                    &[
                        (1, attached.to_string()),
                        (2, json!({"row": "tool", "output": "toolNoise"}).to_string()),
                        (
                            3,
                            json!({"row": "assistant", "text": "I asked Kowalski."}).to_string(),
                        ),
                    ],
                )?;
                chats::write_rows(ctx, other, &rows(&["Ask secretName and Wieczorek."]))?;
                restricted::restrict(ctx, other)?;
                Ok(project)
            })
            .unwrap();
        Desk {
            dir,
            store,
            project,
            chat,
            other,
        }
    }

    impl Desk {
        fn at(&self, place: &DraftPlace) -> Vec<Term> {
            let place = serde_json::to_string(place).unwrap();
            let mut terms = ChatTerms(self.store.clone()).terms(&place);
            terms.retain(|term| !BUILT_IN.contains(&term.text.as_str()));
            terms
        }

        fn words(&self, place: &DraftPlace) -> Vec<String> {
            let mut words: Vec<_> = self.at(place).into_iter().map(|term| term.text).collect();
            words.sort();
            words
        }

        fn new_chat(&self) -> DraftPlace {
            DraftPlace::NewChat {
                project: Some(self.project.to_string()),
            }
        }
    }

    fn chat(id: ChatId) -> DraftPlace {
        DraftPlace::Chat { id: id.to_string() }
    }

    #[test]
    fn a_chat_has_its_own_terms_and_never_another_ones() {
        let desk = desk();
        let words = desk.words(&chat(desk.chat));
        assert_eq!(
            words,
            ["Gardenia", "Kowalski", "loadSession", "session_store.ts"]
        );
        assert_eq!(desk.words(&desk.new_chat()), ["Gardenia"]);
        let general = DraftPlace::NewChat { project: None };
        assert_eq!(desk.words(&general), [""; 0]);
        // The restricted one knows its own, and so does a subchat of it.
        let restricted = ["Gardenia", "Wieczorek", "secretName"];
        assert_eq!(desk.words(&chat(desk.other)), restricted);
        let parent = desk.other.to_string();
        assert_eq!(desk.words(&DraftPlace::NewSubchat { parent }), restricted);
    }

    #[test]
    fn a_chat_on_another_device_has_them_from_its_copy() {
        let desk = desk();
        let id: ChatId = "00000000-0000-7000-8000-0000000000aa".parse().unwrap();
        let head = Head {
            chat: id,
            owner: "aa".into(),
            owner_name: "Laptop".into(),
            hops: 0,
            project: desk.project,
            agent: "claude".into(),
            title: "Far".into(),
            archived: None,
            archive_sig: None,
            mark: None,
            mark_sig: None,
            parent: None,
            parent_sig: None,
            status: ChatStatus::Idle,
            mode: Mode::Ask,
            created_ms: 1,
            updated_ms: 1,
            rev: 1,
            rows: 1,
            branch: None,
            continued_from: None,
            proof: Proof::default(),
        };
        let row = MirrorRow {
            seq: 1,
            owner_rev: 1,
            json: rows(&["We use farAway."]).remove(0).1,
            sig: Vec::new(),
        };
        desk.store
            .write_blocking(move |ctx| mirrors::apply(ctx, &head, &[row], true))
            .unwrap();
        assert_eq!(desk.words(&chat(id)), ["Gardenia", "farAway"]);
    }

    #[test]
    fn the_projects_files_and_the_users_words_count_too() {
        let desk = desk();
        let root = desk.dir.path().join("files");
        for folder in ["src/a/b/c", "node_modules", ".git"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in [
            "main.cpp",
            "src/a/deep.rs",
            "src/a/b/c/tooDeep.rs",
            "node_modules/theirs.js",
            ".git/hidden.txt",
        ] {
            std::fs::write(root.join(file), "contentsName").unwrap();
        }
        let outside = desk.dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("outside.txt"), "").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let (project, path) = (desk.project, root.to_str().unwrap().to_owned());
        desk.store
            .write_blocking(move |ctx| {
                chats::set_folder(ctx, project, Some(&path))?;
                ctx.set_setting(id::DICTATION_WORDS, None, json!(["nextest"]))?;
                ctx.set_setting(id::PROJECT_WORDS, Some(project), json!(["Vanhanen"]))
            })
            .unwrap();
        let words = desk.words(&desk.new_chat());
        assert_eq!(
            words,
            ["Gardenia", "Vanhanen", "deep.rs", "main.cpp", "nextest"]
        );
        let own = desk.at(&desk.new_chat());
        assert_eq!(own[0], Term::new("nextest", Kind::Own));
        assert_eq!(own[1], Term::new("Vanhanen", Kind::Own));
        // Another project's words stay there.
        assert_eq!(
            desk.words(&DraftPlace::NewChat { project: None }),
            ["nextest"]
        );
    }

    #[test]
    fn many_files_leave_room_for_what_the_chat_says() {
        let desk = desk();
        let root = desk.dir.path().join("files");
        std::fs::create_dir(&root).unwrap();
        for n in 0..250 {
            std::fs::write(root.join(format!("module_{n}.rs")), "").unwrap();
        }
        let (project, path) = (desk.project, root.to_str().unwrap().to_owned());
        desk.store
            .write_blocking(move |ctx| chats::set_folder(ctx, project, Some(&path)))
            .unwrap();
        let words = desk.words(&chat(desk.chat));
        for word in ["Kowalski", "loadSession"] {
            assert!(words.iter().any(|one| one == word), "{word}");
        }
        assert!(words.len() > 100, "the files' too");
    }

    #[test]
    fn a_home_folder_is_not_read() {
        let home = crate::folders::home_from_environment();
        assert_eq!(files(home.clone()), [""; 0]);
        assert_eq!(files(home.parent().unwrap().to_path_buf()), [""; 0]);
    }

    #[test]
    fn a_place_that_is_gone_or_nonsense_has_none() {
        let desk = desk();
        for id in ["00000000-0000-7000-8000-0000000000bb", "nonsense", ""] {
            assert_eq!(desk.at(&DraftPlace::Chat { id: id.into() }), []);
        }
        assert_eq!(ChatTerms(desk.store.clone()).terms("nonsense"), []);
    }
}
