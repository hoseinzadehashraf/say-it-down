# Say It Down

Type by talking, in any app. Say It Down is a small round button that stays on top of your screen. Hold a shortcut, speak
and let go: your words are typed where your cursor is, as if you had used the keyboard.

It runs on **Windows, Mac and Linux**, knows **73 languages**, and recognises speech **on your own computer**. What you
say is never sent anywhere, unless you want it [typed in another language](#typing-in-another-language).

![Dictating into TextEdit on a Mac](docs/mac.png)

On Windows it can also [write a meeting](#writing-a-meeting): you see the text live, with who says what, and [a translation](#translating-a-meeting) next to it if you want.

**Contents:** [Quick start](#quick-start) · [Using it](#using-it) · [Typing in another language](#typing-in-another-language) · [Writing a meeting](#writing-a-meeting) · [Settings](#settings) · [Languages](#languages) ·
[Install](#install) · [Privacy](#privacy) · [If something doesn't work](#if-something-doesnt-work) ·
[How it works](#how-it-works) · [Development](#development) · [Licence](#licence)

## Quick start

1. [Install](#install) and start it. The round button appears near the lower right corner of the screen.
2. Click where you want to write, in any app.
3. Hold **Ctrl+Alt+Space** (on a Mac **Control+Shift+Space**), talk when the button says "Recording…", and let go.

The first time you use a language, its speech model is downloaded (about 35 MB). The button says so and shows the
progress.

## Using it

| To do this | Do that |
|---|---|
| Dictate with the keyboard | Hold the shortcut while you talk. The text is typed when you let go: the held keys would turn it into shortcuts. |
| Dictate with the mouse | Hold the left mouse button on the round button. Each sentence is typed as you finish it. |
| Dictate without holding | Turn **Push to talk** off in the settings. The shortcut or a click then starts, and the next one stops. |
| Change the language | Switch your keyboard's language as you always do, such as with Win+Space. The button shows the new one. |
| Speak one language and type another | [Add a button for it](#typing-in-another-language) in the settings, and hold that one. |
| Move the button | Drag it. It settles at the nearer side of the screen and remembers its place. With push to talk, move the mouse as soon as you press; after that you are talking. |
| Open the settings | Right-click the button, or click the icon by the clock (in the menu bar on a Mac). |

What the button shows, on a light and a dark system:

![All states of the button](docs/states.png)

From the top: at rest; under the mouse; waiting for the microphone; recording; the words it hears, live; the same in Persian; recording without
holding, where a click stops it; writing a meeting; downloading what a meeting needs; a meeting that is saved; downloading a language; a failed download; a problem with the microphone; a new version
that is ready; a keyboard language that has no speech model; and the buttons for [typing in another language](#typing-in-another-language), stacked on the first one. A red dot on the icon by the clock also means that it is recording.

## Typing in another language

Speak Persian, and have English typed. For each pair of languages that you add, there is one more round button on the
screen, such as "FA→EN", stacked on the first one. The button that you hold decides what is typed:

- **The lowest one** types what you say, in the language of your keyboard. The shortcut does the same.
- **Each of the others** has its own two languages, whatever your keyboard is set to.

To add one, choose **Add** next to **Type in another language** in the settings, then what you speak and what to type. There is room
for six. A right click on one of these buttons brings you back there, to add more or remove them. The speech model of a
language that you add is downloaded at once.

Unlike the recognition, this does not happen on your computer. It uses a service that you choose, the same one as for
[meetings](#translating-a-meeting). The first time, it asks for its address, key and model, and tries them. **Change** changes them later. The buttons appear once it works. With a
program on your own computer, such as Ollama, nothing leaves it.

- Each sentence is translated when you finish it, and typed as soon as its translation is there. The button says "Translating…" until then,
  so leave the cursor where the text should go.
- While you talk, the button shows your own words, as it heard them.
- You can go from one button to another at once. Everything is typed in the order in which you said it.
- If the service can't be reached or refuses, **your own words are typed instead**, and the button says why. Nothing that
  you said is lost.
- What you say into the lowest button is never sent.
- **What is sent**: the words of the sentence, with up to three from the minute before it, so that the service understands them. The
  sound is not sent, and Say It Down keeps nothing of it. It may cost money, on your account at the service.
- A translation can be wrong. Read it before you send it to someone.

## Writing a meeting

For now this is on Windows only. Choose **Meetings** in the menu of the icon by the clock, or **Open** next to "Meetings
and recordings" in the settings. Then start in one of these ways:

- **Start meeting** begins a new text. **New meeting**, above the list, brings you to it from anywhere.
- **Continue** goes on in an earlier one: choose it in the list first. What is new comes under a line with the date.
- **Import a recording** writes [one that you have already](#importing-a-recording).

The window shows the text as it is said. Each speaker has a colour, and words in italics may still change:

![A meeting while it is written](docs/meeting.png)

What your microphone hears is "Me". The people that your computer plays are told apart by their voices, as "Speaker 1",
"Speaker 2" and so on. Scroll back to read, and choose **Newest words** to go along again. You can also read an earlier
meeting meanwhile: **Stop meeting** stays above the list. Or close the window: the meeting goes on, and **Open** at the
round button brings it back.

**Language that is spoken** is the language of the meeting. Click it and type to search, such as `german`, `deutsch` or `de`. It can be
another one than that of your keyboard, and is remembered. The first meeting downloads a model for voices (27 MB), and the speech model of the language if you don't have
it yet. The meeting starts by itself when they are there.

**Stop meeting**, or a click on the round button, ends it. All meetings are in the list, the latest first. Choose one, with
the mouse or the arrow keys, to read it, and to:

- **Change its name**, above the text. At first it is the date and time. You can do this during the meeting too.
- **Who spoke?** Give the speakers their names, and they go into the text. If one person became two speakers, give both
  the same name. The next meetings [recognise them](#people-it-knows).
- **Export** it as Markdown (`.md`) for notes, wikis and the like, or **Open file** in your text editor. With a translation, it
  asks what you want: both, only the translation, or only the text.
- **Delete** it. Say It Down asks first, and the text goes to the Recycle Bin. A file that you exported stays.

The meetings are text files in **Documents › Say It Down**, with the same names as in the list:

```
Meeting on 2026-03-09 at 10:02, in English

[10:02:14] Me: Shall we start?
[10:02:17] Speaker 1: Yes. Let me share my screen.
[10:02:21] Speaker 2: I can see it.
```

**If the app or the computer stops in the middle**, what was said is not lost. Each sentence goes to the disk as soon as it
is known, and about once a second also the words that are still being said. The next start puts them into the text, and
says so. **Continue** then goes on in it.

When the meeting ends, all voices are compared once more, and speakers that were wrong are corrected in the file, unless
you have changed it meanwhile.

- **Tell the others first.** In many places you need their permission.
- **Use headphones.** Without them your microphone hears the others too. Say It Down leaves out what it hears twice, but
  not always all of it.
- The speakers are a guess from their voices, so check who said what if it matters. In 15 test recordings of meetings and
  broadcasts, two minutes each, 97% of the talk had the right speaker at the end. Two people who talk at once, or very
  short answers, are where it goes wrong. "Others" is someone it can't tell.
- It writes in one language. What is said in another one comes out wrong.
- It hears everything that the computer plays, such as music and videos, on the output device that is set as default in
  Windows. If your meeting app plays on another device, choose the same one in both.
- You can't dictate while a meeting is being written.

### Importing a recording

Choose the **Language that is spoken** in it, then **Import a recording**, and a file: a voice message, a recording of your phone, or what a meeting
app has saved. MP3, M4A, WAV, OGG, Opus (such as voice messages of Telegram and WhatsApp), FLAC, AIFF and CAF can be
read, and the sound of MP4, MOV, WebM and MKV videos.

This is much faster than to play it: an hour of it takes four to five minutes on a computer of 2014 with four cores. You see the text grow, and how far it is. **Stop import** keeps what is written until then.

The text gets the name of the recording, and is in the list like a meeting. You can do the same with it: names for the speakers, a
translation, export. Two things are different:

- The times count from the beginning of the recording: `[00:12:34]` is where you find it in there.
- Nobody is "Me". You are one of the speakers, and can give yourself your name.

The recording itself is only read. It is not copied, changed or sent anywhere.

### Translating a meeting

Switch on **Translate into** and choose a language, before or during the meeting. The text gets a second column, and each sentence gets
its translation next to it, already while it is being said. Both sides are one list, so they always scroll together, and go along
with the newest words like the text itself.

This is the one thing that Say It Down does not do on your computer. It uses a service that you choose, and the first time
it asks for:

- **Address**: `https://api.openai.com/v1`, or that of any other service that works like OpenAI's "chat completions". It can
  also be a program on your own computer, such as Ollama (`http://localhost:11434/v1`): then nothing leaves it.
- **API key**: from your account at the service. A program on your own computer often needs none.
- **Model**: its name, as the service writes it. Small and fast ones keep up best. Say It Down asks it to answer without
  thinking first, or with as little as it can.

**Try and save** translates one sentence to see whether it works. **Set up**, next to the language, changes all this later,
and has these switches:

- The translation appears word by word while the service writes it, if the service can do that. "…" at the end means that
  more is coming.
- **Also unfinished sentences** is on at first: a sentence is translated about every 2 seconds while it is being said, in
  grey, and once more when it is finished. The text can change until then. Turn it off to send only finished sentences: that
  takes a few times fewer requests.
- **What is sent**: the words of each sentence, with a few sentences before it so that the service understands
  them. The sound, the names and the times are not sent. See what the service does with your text, and tell the others.
- **It may cost money**: the service counts what you send, on your account. A finished sentence is not
  sent twice, but unfinished ones are sent again as they grow.
- **Earlier meetings** are not sent by themselves. Open one and choose **Translate** above the text if you want that.
- If the service can't be reached or refuses, the window says why. The lines wait, and it tries again by itself.
- **Put it into the text file**: each sentence gets its translation on a line below, once the meeting has ended. While this
  is on, it also goes for each earlier meeting that you open, as far as it is translated. Turn it off, and the translation
  is taken out of the meeting that you have open; others keep theirs.
- **Export** puts both into the Markdown, with the translation as a quote below each sentence, or only one of them. The
  translation alone gets a file of its own, such as `Budget (German).md`. A line without a translation is marked in it.
- **How far it is**: an import is often done before its translation. The window counts the lines, the list says
  "Translating…", and the round button tells when the translation is complete. If you quit before, open the meeting later and
  choose **Translate** for the rest.
- Translations are kept until you delete the text of the meeting.

### People it knows

When you give a speaker a name, Say It Down remembers the voice. In the next meetings this person has the name from the
start, or after a few sentences: until then they are "Speaker 1", and at the end all of the text is put right.

- Only names that you wrote yourself count. If it takes someone for another person, correct it under **Who spoke?**, and it
  learns that too.
- If you continue a meeting, it also recognises the speakers in it without a name, so "Speaker 2" stays "Speaker 2".
- It takes about 5 seconds of speech, in two sentences or more, to recognise someone, and 3 seconds to remember them. Who
  says less stays a number.
- In 33 recorded meetings, with 35 people who often met again, it knew 56 of 57 people from another meeting, gave nobody a
  wrong name, and took none of 68 strangers for someone it knew. The equipment was much the same in all of them, so
  another headset or a bad connection may make it harder. Check the names if it matters.
- To forget someone, choose **Show** next to "It knows … people" in the settings, and **Forget** next to
  their name. To forget all, and keep no voices from then on, turn **Remember voices** off there.

A voice that can recognise someone is personal data, and in many countries the law protects it specially. Tell the people
in your meetings that you keep it, and forget those who don't want that.

## Settings

![The settings](docs/settings.png)

- **Push to talk**: on, it records only while you hold the shortcut or the button. Off, you start and stop it. On at first.
- **Type in another language**: [adds a round button](#typing-in-another-language) for each pair of languages. There are none at first.
- **Start with Windows** (or your Mac, or your computer): opens Say It Down when you sign in. On at first.
- **Keep Say It Down up to date**: [installs new versions](#updates). On at first.
- **Meetings and recordings**: **Open** [writes meetings](#writing-a-meeting), and has the list of them. Windows only.
- **Remember voices**: [recognises people](#people-it-knows) whom you named in an earlier meeting. Below it, **Show** has
  their names. If you turn it off, it asks first, and then deletes all voices. On at first. Windows only.
- **Check for updates**: looks for better speech models and a newer Say It Down now. It also does so at each start and
  once a day.

## Languages

Say It Down writes in the language of your keyboard:

Afrikaans, Albanian, Amharic, Arabic, Armenian, Assamese, Azerbaijani, Bangla, Bashkir, Belarusian, Bosnian, Bulgarian,
Burmese, Cantonese, Chinese (simplified and traditional), Croatian, Czech, Danish, Dutch, English, Estonian, Finnish,
French, Georgian, German, Greek, Gujarati, Hebrew, Hindi, Hungarian, Icelandic, Indonesian, Italian, Japanese, Kannada,
Kazakh, Khmer, Korean, Kurdish (Sorani), Kyrgyz, Lao, Latvian, Lithuanian, Macedonian, Malay, Malayalam, Marathi,
Mongolian, Norwegian, Odia, Persian, Polish, Portuguese, Punjabi, Romanian, Russian, Serbian, Sinhala, Slovak, Slovenian,
Spanish, Swedish, Tajik, Tamil, Tatar, Telugu, Thai, Turkish, Turkmen, Ukrainian, Urdu, Uzbek and Vietnamese.

Some languages share a model, such as English, Russian and Ukrainian: after the first, the others need no download.

## Install

Download the file for your system from the [latest release](../../releases/latest). Say It Down is a beta, and its files are
not signed: Windows and the Mac warn you the first time. Earlier versions are in the [list of releases](../../releases).

### Windows

Put `say-it-down.exe` in a folder where it can stay, such as `%LOCALAPPDATA%\Programs\Say It Down`, and start it. If
Windows says that it protected your PC, choose **More info → Run anyway**. There is no installer, and it needs no
administrator rights.

### Mac

For macOS 11 or newer, on Intel and Apple processors.

1. Open the `.dmg` and drag **Say It Down** to Applications.
2. Start it. The Mac refuses the first time: open **System Settings → Privacy &
   Security** and choose **Open Anyway**.
3. Allow the **microphone** when asked, and **Accessibility**, which the Mac wants before an app may type. The Mac can ask
   for these again after an update.

### Linux

Install the `.deb` (Ubuntu, Debian) or the `.rpm` (Fedora), then start Say It Down from your applications.

| Your desktop | Shortcut | Typing |
|---|---|---|
| X11, any desktop | Works | Works |
| Wayland with GNOME 48 or newer, or KDE Plasma 6 | You approve it once | You approve it once |
| Wayland with an older GNOME, such as Ubuntu 24.04 | Not offered by the desktop: use the button, or choose "Ubuntu on Xorg" when you sign in | You approve it once |

Typing on Wayland has not been tried on a real desktop yet. GNOME shows the icon by the clock only with the AppIndicator
extension, which Ubuntu has.

### Updates

Say It Down looks for a new version at each start and once a day.

- **Windows**: it is installed by itself, and used from the next start. The button tells you when it is ready, and
  **Restart** uses it at once.
- **Mac**: the button tells you, and **Update** installs it. Choose **Restart** then, and allow **Accessibility** again:
  without a paid Apple certificate, the Mac takes each version for another app.
- **Linux**: the button tells you, and **Update** installs the new `.deb` or `.rpm`. Your system asks for your password.

A meeting is never ended by this. Before a new version takes the place of the old one, its checksum must match the one on
GitHub, and on Windows and the Mac it must also start. Turn **Keep Say It Down up to date** off in the settings if you
don't want this. **Check for updates** still finds new versions then, and asks before it installs one.

Versions up to 0.2.2 can't do this: download a newer one once. One that you built yourself is never replaced.

### Remove it

Turn "Start with…" off in the settings, choose **Quit** there, and delete the app. Its models and settings are in:

| System | Folder |
|---|---|
| Windows | `%LOCALAPPDATA%\Say It Down` |
| Mac | `~/Library/Application Support/Say It Down` |
| Linux | `~/.local/share/say-it-down` |

## Privacy

- Speech is recognised on your computer. No sound is sent anywhere or ever saved to disk, and no text is sent anywhere
  either, unless you switch on the translation [of what you dictate](#typing-in-another-language) or [of meetings](#translating-a-meeting).
  Neither happens until you set it up.
- Then the words that you say into a button for two languages, or those of the meeting, go to the service that you chose, and to nobody
  else: the window says to which one. Its key is kept in `translation.key` in the [folder of the app](#remove-it). Windows encrypts it, so that only
  your account on this computer can read it. The translations of meetings are there too, in `translations`.
- What you dictate is not saved either. A meeting is: its text, and only that, goes into a file in your Documents folder,
  and stays until you delete it. Until the meeting ends, its last words are also in `meeting.json` in the
  [folder of the app](#remove-it). If OneDrive or another app backs up that folder, it copies the file too.
- To tell the speakers of a meeting apart, their voices are compared on your computer. The sound is only in memory, and is
  gone when the meeting ends.
- What is measured of a voice, 256 numbers, is kept in `voices.json` in the [folder of the app](#remove-it), so that the next
  meetings [know the person](#people-it-knows). Nobody can hear the voice from them, but they can recognise the person, so
  treat the file as private. It is not sent anywhere, and is not in your Documents folder, where other apps could copy it.
  A voice with a name stays until you choose **Forget**; one without a name goes when the text of its meeting is deleted. With
  **Remember voices** off, nothing of a voice is kept after the meeting.
- The microphone is on only while the button says "One moment…" or "Recording…", and during a meeting. What the computer
  plays is recorded only during a meeting.
- To [keep itself up to date](#updates), it asks GitHub for the list of releases and downloads new ones from there. Nothing
  about you is sent, but like every website GitHub sees your internet address. This can be turned off in the settings.
- The only other connection is to [huggingface.co](https://huggingface.co/TelegramMessenger/TinyASR), to download speech models,
  look for newer ones, and download the [model for voices](https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM). Every download is checked before it is used.
- There is no account and nothing is measured or reported.

## If something doesn't work

| What you see | What to do |
|---|---|
| "Can't use Ctrl+Alt+Space" | Another app has this shortcut, or your Linux desktop doesn't offer shortcuts to apps. Close the other app and start Say It Down again, or use the button. |
| "Can't use the microphone" | Connect one, and allow it for desktop apps. The **Settings** button on the message opens the right page. |
| "Can't hear the microphone" or "the speakers" | The meeting goes on with the other one, and this one is tried again every second. Connect a device, or choose one in the sound settings of Windows. |
| "Can't tell voices apart this time" | The model for voices couldn't be downloaded. This meeting has "Others" for all of them, and the next one tries again. |
| "Couldn't save the meeting" | Check the free space on your disk, and that apps may write in your Documents folder. |
| "…doesn't accept the key", "…doesn't know this address or model" | The service for the translation refuses. Choose **Set up** next to it. The meeting itself goes on, and so does the translation once it works. |
| "Typed without translation" | The service for the translation didn't answer or refused, and the line below says why. Your own words were typed. **Settings** opens its address, key and model. |
| "Couldn't read the recording" | It is damaged, protected against copying, or of a kind that isn't [in the list](#importing-a-recording). Open it in another app, and save it as MP3 or WAV there. |
| "No words found in the recording" | Usually the **Language that is spoken** isn't set right. Choose the right one and import again. |
| "Couldn't read all of the recording" | It is damaged from some place on, as when a phone ran out of power. The text until there is saved. |
| "Your last meeting was cut off" | The app or the computer stopped during a meeting. Its text is saved: **Open** shows it, and **Continue** goes on in it. |
| "Can't type into this app" | On Windows, the app runs as administrator. Click another app: your text waits. Or run Say It Down as administrator too. |
| "Allow Say It Down to type" | On a Mac, turn it on under Accessibility. On Linux, approve the question of your desktop. Your text waits until you do. |
| "Couldn't download…" | Check your internet connection and choose **Retry**. |
| "Couldn't update Say It Down" | Choose **Download** and install the new version yourself. On Windows, the app may be in a folder where only an administrator may write: put it in another one. On a Mac, drag it to Applications first. |
| "… isn't supported" | There is no speech model for your keyboard's language. Switch to another keyboard language. |
| "One moment…" | The microphone is starting. Speak when it says "Recording…". Over Remote Desktop this takes about a second, and it can also take a while with Bluetooth. |
| The wrong language is written | The button shows the language it uses. Switch the keyboard's language in the app you are typing in. |
| On a Mac, no text after an update | Allow it again when the Mac asks. If it doesn't ask, remove Say It Down from the Accessibility list, and add it again. |

## How it works

```
shortcut or button ─→ controller ─→ microphone ─→ speech recognition ─→ typist ─→ the app you are in
keyboard language ──↗      ↕                              ↑
                    floating button                 speech models
```

- The **controller** decides everything: what the button shows, and when to record, download and type.
- The **microphone** sound is converted to 16 kHz and passed to [tinyasr](https://github.com/dkaraush/tinyasr), which
  finds where speech begins and ends, and turns it into text while you are still talking.
- The **typist** sends one character at a time, no faster than the app takes them, and waits while keys such as Ctrl are
  held. On Windows and X11 it presses the real keys of your keyboard's layout where it can. Line breaks and tabs are typed
  as spaces, so that it never presses Enter for you.
- A **meeting** has two recognitions side by side, one for the microphone and one for what the speakers play. It puts
  their sentences in order of time, and leaves out words that the microphone heard from the speakers. If the computer is
  too slow for both, it shows new words less often until it has caught up.
- To tell **who speaks**, the sound of each phrase is turned into a voice print: 256 numbers that are alike for the same
  person. Phrases with prints that are alike get the same speaker.
- A new **speech model** replaces the old one only after its checksum matches and it could be loaded.

## Development

You need [Rust](https://rustup.rs), and on Linux also `libasound2-dev libfontconfig-dev pkg-config`.

```
cargo run -p say-it-down
cargo test -p say-it-down
```

### Where things are

| Folder | What it has |
|---|---|
| `app/src/controller.rs` | The behaviour. It knows no windows or devices, so its tests cover it on all systems. |
| `app/src/ui.rs` | Connects the windows, the mouse and the devices to the controller |
| `app/src/platform/` | One file for each system: keyboard language, typing, shortcut, window, starting with the computer |
| `app/src/speech.rs`, `audio.rs` | Recognition and the microphone |
| `app/src/meeting.rs` | Writing a meeting, or a recording, into a file |
| `app/src/recording.rs` | Reading the sound of a file, for the import |
| `app/src/transcripts.rs` | The files of meetings: the list, names, Markdown, and what a crash left |
| `app/src/people.rs` | The voices that are remembered between meetings |
| `app/src/translate.rs`, `ui/translation.rs` | Translating meetings and dictation: the service, and the text of a meeting next to the other |
| `app/src/ui/meetings.rs` | The window with the meetings |
| `app/src/voiceprint.rs`, `speakers.rs` | What a voice is like, and which phrases are of the same person |
| `app/src/models.rs`, `voices.rs` | Downloading and updating models, and which model a keyboard language uses |
| `app/src/updater.rs` | Newer versions of the app. Installing them is in `platform/`. |
| `app/src/typist.rs`, `settings.rs` | Typing in order, and what is remembered between runs |
| `app/ui/` | The interface, in [Slint](https://slint.dev) |
| `app/tests/` | Tests with real key events, for X11 and Mac |
| `engine/tinyasr/` | A copy of tinyasr. Its commit is in `COMMIT`; what was changed since is marked with "Say It Down". |
| `vendor/softbuffer/` | softbuffer 0.4.8 with one line changed, for see-through windows on a Mac |
| `packaging/` | The Mac app, and the Linux menu entry |

### More tests and tools

| Command | What it does |
|---|---|
| `cargo test -p say-it-down -- --ignored _the_real_` | Checks the connection to the host of the models, and downloads the one for voices |
| `xvfb-run -a cargo test -p say-it-down --test x11 -- --ignored --test-threads 1 --skip the_app` | Types and uses the shortcut on a private X11 display |
| `cargo test -p say-it-down --test mac -- --ignored` | Tries the whole app on a Mac. It takes over the mouse and the keyboard. |
| `cargo run -p say-it-down --example microphone -- raw` | Shows what the system reports about the microphone, for two seconds. `times` measures how fast it starts, `speakers` tries to record what the speakers play, and nothing tries the app's own code. |
| `cargo run --release -p say-it-down --example meeting -- <me.wav> <others.wav> <models> <folder> <seconds> [language]` | Writes a meeting from two recordings, in real time or, with 0 seconds, as fast as it can |
| `cargo run --release -p say-it-down --example import -- <recording> <models> <folder> [language]` | Imports a recording, and shows what is reported and when |
| `cargo run -p say-it-down --example preview -- preview.png` | Draws every state of the button and all pages of the windows, light and dark, as in the pictures above |
| `say-it-down --test-recording <file.wav> <process id> [<others.wav>]` | Uses a recording (16 kHz mono float) in place of the microphone, types only into that process, and has settings of its own. The second recording is the others in a meeting. |

### Packages

GitHub builds and tests every push to `main` that changes more than texts and pictures, on all three systems: see
`.github/workflows/build.yml`. Mac minutes cost more of a GitHub plan than the others. To make the packages yourself:

- **Windows**: `cargo build --release -p say-it-down`
- **Mac**: `packaging/mac.sh`, which needs a Mac
- **Linux**: `cargo build --release -p say-it-down`, then `cargo deb -p say-it-down --no-build --no-strip` and
  `cargo generate-rpm -p app`

Each of these pushes that passes on all three systems also becomes a release, with the commit messages as its list of
changes. GitHub counts the last number of the version up by itself: 0.2.1, 0.2.2 and so on. For a bigger step, set the
version in `app/Cargo.toml`, such as `0.3.0`. For a push without a build and release, write
`[skip ci]` in the message of its last commit. With a pull request, write it only in the message of the merge: in the
commits of the pull request it also skips the checks that `main` requires, and then it can't be merged.

Only these releases update themselves: the build sets `SAY_IT_DOWN_UPDATES`. The app takes the file for its system by the
end of its name (`.exe`, `.dmg`, `.deb`, `.rpm`), so a release needs one of each. The new app must answer `--version` with
the version of its release.

## Licence

GPL-3.0-or-later. tinyasr and its models have this licence, and Slint is used under GPL-3.0. If you pass the
app on, changed or not, its source code must be available under the same licence.

Recordings are read by [Symphonia](https://github.com/pdeljanov/Symphonia) and
[symphonia-opus](https://github.com/jiztastamablastamarang/symphonia-opus), under MPL-2.0.

The model for voices is
[wespeaker-voxceleb-resnet34-LM](https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM) by the WeSpeaker
project, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). It is downloaded unchanged.
