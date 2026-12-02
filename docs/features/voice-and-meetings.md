# Voice and meetings

Decisions: D5, D15, D25.

## Voice

- **Dictation** in every composer, with any agent.
- **Voice mode.** A hands-free spoken back-and-forth with the model selected
  in the chat. Replies are shaped for talking: short, one point at a time.
  - Voice activity detection ends turns. Speaking over her stops playback
    (barge-in).
  - Text-to-speech speaks sentence by sentence.
- **German and English.** Speech engines are device capabilities:
  - **Mac:** Apple's on-device speech recognition, plus Apple or neural voices.
  - **Android:** the platform recognizer or an on-device model.
- **Voice chats** are ordinary chats in a project (General by default).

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
