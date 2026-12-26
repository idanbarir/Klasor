# Translating Klasor

You need a text editor, and no programming. Every language is one file with lines like this:

```json
"new_folder": "New folder",
```

The part before the colon is a name that Klasor uses and stays as it is. The part after it is what people see, and is yours to translate.

## Correct a word or a sentence

1. Open the file of your language in [`locales`](../locales), such as `ar.json`, and press the pencil.
2. Change the text and press *Commit changes*. GitHub offers to send the change to Klasor.

Or [open an issue](https://github.com/idanbarir/Klasor/issues) and write what should be changed. That is just as good.

## Add a language

1. Download [`en.json`](../locales/en.json) and name it after your language: `fr.json`, `de.json`, `fa.json`.
2. Translate. What you leave out stays in English, so a part is welcome too.
3. Put the file in `~/.config/klasor/languages` (make the folder) and start Klasor again. Your language is now in Settings, *Look and language*.
4. When you are satisfied, attach the file to [an issue](https://github.com/idanbarir/Klasor/issues), or send a pull request.

The short guide is in [`locales/guide`](../locales/guide), one text file for each language, and can be translated in the same way.

## Good to know

- `{n}`, `{a}`, `{b}`, `{d}`, `{m}` and `{y}` are replaced by a name, a number or a part of a date. Keep them, anywhere in the sentence.
- `lang_name` is the name of the language in the language itself.
- `rtl` is `yes` for languages written from right to left, and turns the whole window around.
- `months`, `months_short` and `weekdays` are lists with a comma and a space between the words. The week starts on Monday.
- Lines that end in `_two` or `_few`, such as `items_few`, are for languages with a special form for two or for a few (3 to 10), such as Arabic. If yours has none, leave them out.
- Short is good. Many of the texts are on buttons and in menus.

The Arabic texts were written with the help of AI and still need the eyes of people who speak the language. Corrections are very welcome.
