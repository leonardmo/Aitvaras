# Voice and meetings

Decisions: D5, D15, D25.

## Voice

- **Dictation** in every composer, with any agent (below).
- **Voice mode.** A hands-free spoken back-and-forth with the model selected
  in the chat. Replies are shaped for talking: short, one point at a time.
  - Voice activity detection ends turns. Speaking over her stops playback
    (barge-in).
  - Text-to-speech speaks sentence by sentence.
- **German and English.** Speech engines are device capabilities:
  - **Dictation:** one model in the shared core, the same on the Mac and Android.
  - **Voice mode, Mac:** Apple's on-device speech recognition, plus Apple or
    neural voices.
  - **Voice mode, Android:** the platform recognizer or an on-device model.
- **Voice chats** are ordinary chats in a project (General by default).

## Dictation

Decision: D40. What the user sees: `design/components/composer.md`, "Dictation".

- **The sound stays on the device the user speaks into,** also when the chat
  runs on another one: nothing in the remote protocol takes sound. Only the
  text goes to the chat, like typed text. It works without internet and with
  "Local only" on.
- **A recording is a file of its own** in Aitvaras's state folder, readable for
  the user only and left out of backups. It is deleted as soon as its text is in
  the message, or when the user deletes it. It never gets into the database, the
  log or the sync, and no log or error quotes what was said.
- **Nothing said is lost.** The file grows while the user speaks. When a call
  takes the microphone, the app ends or the engine fails, the recording stays
  with its chat and can be tried again. It is deleted only once its text is
  saved with the message. A retry never sends by itself. What
  nobody tried again or deleted for 7 days goes at the next start, because its chat may be gone.
- **At most 30 minutes,** then it stops and becomes text.
- **The model** is NVIDIA's Parakeet TDT 0.6B v3: 25 languages, detected by
  itself, with punctuation. `core/crates/aitvaras-dictation/model.json` pins the
  one file with its size and SHA-256. It is downloaded once per device, after
  the user saw its size and agreed; the download goes on where it stopped. A
  device with too little memory or disk is told before the first byte.
  Downloading and removing pass the policy and are in the log.
- **Checked every time it is loaded,** not only after the download, because
  native code reads it.
- **The engine is a program of its own,** `aitvaras-dictate`, started with each
  recording and gone after it. Native code that reads a large file and sound can
  crash; then this program ends, the app goes on and the recording is still
  there. It also gives the model's memory back at once. The model is loaded
  while the user speaks. On the Mac it runs in the sandbox, without network and
  without the user's files; on Android it has the app's own rights.
- **It is whisper.cpp,** built by `make dictate` and `make dictate-android` from its source at the commit in
  `core/crates/aitvaras-dictation/engine/source.json`; nothing prebuilt is
  downloaded. The program around it is `engine/main.cpp`. What it is asked and
  answers is in `src/engine.rs`: another engine only has to do the same.
- **The model hears 12 to 25 seconds at a time,** cut where the user pauses. In
  one long piece it dropped whole sentences where the language changed. It also
  keeps the memory at about 1 GB, however long the recording is. `model.json`
  asks for more, so that a device with less than 4 GB, which would swap or end
  other apps, is told instead.
- **The Mac compiles the engine's GPU programs once,** at its first start after
  an install or update (about 10 seconds), and keeps them in a folder that only
  the engine uses, the only one it may write.
- **On Android the engine comes with the app as a native library**
  (`libaitvaras-dictate.so`, built by `make dictate-android`), because an app may
  start only programs that Android unpacked at its installation, never one it
  wrote or downloaded itself. The package is unpacked for that
  (`useLegacyPackaging`), and CI checks both.
- **The phone's microphone** is read at 16 kHz, what the model wants, with
  Android's source for speech recognition. Android doesn't tell an app that
  another one has the microphone: it delivers silence. So the app asks Android
  four times a second whether it is silenced.
- **The download on Android** trusts the system's certificates, which the core
  reads from their files. The way that asks Android itself needs Java set up at
  every start and ends the download without a word if it isn't.

### Terms

The engine writes rare words as ordinary ones that sound alike: "Uni FFI" for
`UniFFI`, "Howalski" for Kowalski. So what it heard is compared with the terms
of the message's chat (`core/crates/aitvaras-dictation/src/terms.rs`).

- **Where terms come from,** the strongest first: the user's own words (Settings,
  "Dictation", and the project's page), a few names Aitvaras brings along, the
  project's name, and what the user and the agent wrote in the chat's last 400
  messages, with the names of attached files and of the files in the project's
  folder on this device. A new subchat has its parent's. The chat and
  the files give at most 200 identifiers and 200 names each. A home folder's files
  aren't read.
- **What counts as one:** a word whose shape no ordinary word has (`loadSession`,
  `max_tokens`, `main.cpp`, `Zephyr-7B`), and a word that has a capital everywhere
  in the chat, also within a sentence. Plain lowercase words never, and there is no
  list of ordinary words: what gets lost are rare words, and the chat has them.
- **When a word is replaced:** only when it sounds like the term, by rules for
  German and English. In addition the engine has to have been unsure of it: it says
  how sure it is of each part of a word, and it is sure of nearly all ordinary
  ones. Two kinds need no doubt if they sound the same: a term with such a shape,
  and the user's own words, because the user said how they are written. Otherwise
  the text stays as it was heard. A word of the user's own that is too short to go by
  its sound ("KI", "Kai") only gets its capitals, and only where the engine was unsure.
- **Of terms that sound the same** the longest counts, then the user's own word. Where
  the engine guessed, the user's own also wins over a name the chat spells another way.
- **A word beside a term stays,** unless it brings what was heard closer to the term.
  Where that hardly tells ("UniFFI I"), they are compared word by word. A very short
  word within a term has to be heard itself: "Analysis I" isn't `Analysis II`.
- **Terms are data (D19).** They change how a dictated word is written and nothing
  else. Words with letters that only look like ours aren't terms.
- **A chat's terms stay in that chat,** those of a restricted one (D20) too. Nothing
  is collected or stored: they are read when the recording becomes text.
- **Nothing leaves the device and it works offline.** A chat on another device has
  its terms from its copy here. That device's files aren't asked for. An agent can't
  read the user's words either.
- **It never costs the text.** Without terms, or if they take longer than two
  seconds, the message comes as it was heard.
- **A server has no part in it:** nobody dictates into one. It passes the user's
  words on between devices like every setting for all devices.

**Measured** with sentences read by the Mac's voices, three for each sentence, in
both languages. Each row's sentences were written after the rules were fixed; the
first set then led to two corrections, the second to one that changed no number.

| | Engine alone | Terms (this) | Hints for the engine |
|---|---|---|---|
| First set: terms written right | 14 of 66 | 49 of 66 | 30 of 66 |
| First set: ordinary sentences changed | 0 of 90 | 1 of 90 | 9 of 90 |
| Second set, a chat with 110 terms: written right | 3 of 66 | 51 of 66 | 18 of 66 |
| Second set: ordinary sentences changed | 0 of 90 | 2 of 90 | 27 of 90 |

**Hints for the engine while it listens** were tried and left out. whisper.cpp has
none for this model, so its decoder would need a patch that every update has to
carry. They found fewer terms and damaged ordinary sentences, more so with more
terms, and nothing says which word they changed. The column shows the strength that
found the most.

`cargo test -p aitvaras-dictation --test live -- --ignored` runs recordings of your
own through the real engine and model (the variables are in `tests/live.rs`).

## Meeting mode

- **Sessions.** A recording is an explicit session with start and stop. The
  OS recording indicator stays visible.
- **Capture by platform:**
  - **Mac:** the user's mic plus system/app audio as two channels, and OCR of
    the shared screen or window (changes only, deduplicated).
  - **Android:** mainly the room microphone, with on-device speaker
    separation. Screen capture works there. Other apps' media audio can be
    captured if they allow it, but call audio from meeting apps usually can't.
    Whatever isn't captured is stated in the session.
- **Transcription** is live, plus an optional precise pass afterwards. It uses
  project vocabulary (names and terms from the project), and the language is
  detected per segment.
- **Target chat.** A recording belongs to a project and a chat, either any
  existing chat or a new one. It can be reassigned later as an explicit,
  logged action.
- **Live assistant.**
  - **Answering:** a fast model watches the transcript for open questions that
    project context can answer, and hands them to the chat's model. Short
    answers appear while the meeting runs.
  - **The user can ask too,** referring to anything said earlier.
  - **One chat per meeting** keeps both together. It lives in a project,
    because answering may need commands in its folders.
- **Summary afterwards:**
  - decisions, action items, open questions and notes per topic;
  - action items become task suggestions under normal policy;
  - useful findings can be saved to the project's knowledge;
  - the finished meeting goes into the Aitvaras chat's inbox, where it can
    propose follow-up work in other projects when asked ([dispatcher.md](dispatcher.md)).
- **Consent.** In many places, recording people without their consent is
  illegal. The summary records whether participants knew, and the docs and UI
  say: announce it or don't use it.
- **Raw audio and frames** are discarded after transcription, unless the user
  chooses to keep audio for the precise pass.

## Minimal overlay

A small floating panel for quick voice or text interaction and status. Its
shortcut opens a quick input to the Aitvaras chat ([dispatcher.md](dispatcher.md)). The
companion character is a later idea ([../IDEAS.md](../IDEAS.md)).
It opens without activating Aitvaras, shows on every Space and over full-screen
apps, and hiding it keeps the draft. In the Swift app one key did three things
well: tap to open, hold to talk, double tap to type.

## Lessons from the Swift app

What was learned by using it. The numbers are its values on a Mac: starting
points, not requirements.

**Voice**
- **Speakers and barge-in.** With the system's echo cancellation on, the
  microphone went silent after audio sessions restarted, without an error. So on speakers it listened only while
  silent, and interrupting worked with headphones only. This needs a real test
  before barge-in is promised on speakers.
- **Turns:** 1.2 s of silence ended a turn; shorter cut into natural pauses. An
  interruption counted from about 10 recognized characters. A final result that
  arrives after its turn was sent is ignored, or the turn runs twice.
- **A microphone can start and deliver nothing.** After 2 s without sound data,
  restart once, then say so. The same after a change of the audio device.
- **What is spoken:** very short pieces such as "z. B." don't end a sentence.
  Markdown is removed and an address is read as "link", also when the model was
  told not to write them. Small models follow rules for spoken answers best at
  the end of the instructions.
- **Stop means stop:** queued sentences never go on afterwards. Something she
  says unasked waits until the user's turn is over.
- **Loading:** a neural voice took 30 to 90 s, so the platform's voice spoke
  until then.
- **Open:** a neural German voice was too slow (about 8 s for a sentence), and
  only English ones were in use at the end.
- **Privacy, each with a test:** live recognition never writes audio to disk,
  and logs hold counts and levels, never words or device names.

**Meetings**
- **A recording is never lost and never hangs.** The text is saved every 10 s
  and before any model runs. Each step of stopping has a time limit. When saving
  fails, the text stays and can be saved again. Quitting saves and leaves
  the summary for later.
- **Gaps are shown.** Lost sound, a changed format, an error of the recognizer
  or a source the system ended mark the recording as incomplete. A broken audio
  file doesn't stop the transcript.
- **Sleep:** the device doesn't fall asleep while recording. A closed lid can't be
  prevented, so save first and mark the gap.
- **It doesn't record itself:** its own voice and windows are left out. Voice
  mode and a recording don't use the microphone at the same time.
- **Language:** Apple's recognizer takes one language per session, so detecting
  it per segment needs a way of its own.
- **Precise pass:** a second version next to the live text, never over it. Mix the
  channels of one source, or speech on the second is lost, but keep microphone and
  system audio apart. Skip silence, where models
  invent text. Don't run it next to a chat or voice model.
- **Kept audio:** off, 7 days, or until deleted; about 0.35 GB per hour for
  a mono source, twice that for stereo. Keeping it longer asks for consent again. What a crash left behind stays
  listed and can be deleted.
- **Screen text:** at most every 5 s, without very short text and near-repeats.
- **Labels** say "microphone" and "system audio". They are sources, not speakers,
  and the model that writes the summary is told so.
- **Summary:** long transcripts are summarized in parts. If one part fails, the
  summary is never shown as complete.
