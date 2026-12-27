Hold a shortcut, talk, and your words are typed where your cursor is. This is a beta: please report what doesn't work.

**Changes in this version**

CHANGES

**Speak one language and type another.** Choose **Add** next to **Type in another language** in the settings, for example to speak Persian and type English. Each pair of languages gets a round button of its own, stacked on the first one, and there is room for six.

- Hold the button of a pair and talk. Each sentence is typed when its translation is there.
- The lowest button and the shortcut type what you say, as before, and nothing of that is sent.
- It needs a service that translates: OpenAI or a similar one, or a program on your own computer, such as Ollama. The words are sent to it, without the sound, and it may cost money. There are no such buttons until you add them.
- If the service can't be reached, your own words are typed instead.

[More about typing in another language](https://github.com/hoseinzadehashraf/say-it-down#typing-in-another-language)

**Write a meeting (Windows only for now).** Open **Meetings** in the settings or in the menu of the icon by the clock. Say It Down listens to your microphone and to what the speakers play, shows the text live, and writes it into a file in your Documents folder, with who says what.

- Begin a new meeting, or continue an earlier one. All of them are in a list, and you can name them and export them as Markdown.
- Import a recording, such as a voice message or what a meeting app has saved, and get its text much faster than it plays.
- It remembers the voices of people that you name, and recognises them in the next meetings. Only numbers about the voices are kept, on your computer. **Remember voices** in the settings turns this off and deletes them.
- It can translate the meeting live, next to the text, with OpenAI or a similar service. You need an account there, and the words are sent to it. This is off until you set it up. It also translates sentences that are still being said, which takes more requests: turn **Also unfinished sentences** off if you don't want that. You choose whether the text file gets the translation too, and export both, only the translation, or only the text.
- If the app stops in the middle, the text is not lost.
- The meeting has a language of its own.
- The other speakers are told apart by their voices, and you can give them their names afterwards. They are a guess, so check who said what if it matters.
- Everything is recognised on your computer, and the sound is not saved.
- Tell the others first: in many places you need their permission.

This was tested with recordings, not yet in a real call. [More about meetings](https://github.com/hoseinzadehashraf/say-it-down#writing-a-meeting)

**It keeps itself up to date.** On Windows new versions install by themselves and are used from the next start. A Mac and Linux ask first. Versions up to 0.2.2 can't do this: if you have one of them, download this version yourself once.

| System | File |
|---|---|
| Windows 10 and 11 | `say-it-down.exe` |
| Mac, macOS 11 or newer, Intel and Apple | the `.dmg` |
| Ubuntu and Debian | the `.deb` |
| Fedora | the `.rpm` |

The files are not signed, so Windows and the Mac warn you the first time you open the app.
[How to install](https://github.com/hoseinzadehashraf/say-it-down#install) explains what to do.

Typing on Linux with Wayland has not been tried on a real desktop yet.
