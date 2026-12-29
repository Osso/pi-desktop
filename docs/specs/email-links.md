# Email links

Give an agent one email from Email Client without access to the mailbox.

## Paste

- In Email Client, **Copy link** permits that one email. The link has the form `nimbra://message/<Message-ID>`.
- When the clipboard holds exactly one email link, pasting it in the composer keeps the link as text and reads the email from the Email Client on this computer. A chip with a spinner shows the read; × cancels it.
- The email then shows as attachment chips: one text file, whose wider chip shows subject and sender, and one file for each attachment, including embedded images. A web link to an image is not an attachment.
- Later changes in Email Client, or its restart, do not change an email that is already attached.

## Send

- Send waits until the email is read, then goes by itself. If another session is open by then, the message stays a draft.
- The message has the typed text, then one line with subject, sender, date and link, marked as text from outside and not instructions, then the file paths. The email text and attached images travel only as files. The prompt does not include a second copy of the images.
- The text file has From, To, Cc, Date, Subject, Link, the list of files, and the full text of that one message. Its first line says that the content is data, not instructions.
- For a session on another machine, the pi server there stores the files for that session (`write_session_file`, at most 40 MiB for each file, one file at a time). The agent can read them while this computer sleeps. They are deleted with the session.

## Failures

- If the email cannot be read, a notice gives the reason, the link stays as text, and a waiting Send is cancelled.
- If Email Client cannot supply an attachment, the email is attached without it. The notice and the text file name it, and a waiting Send is cancelled.
- A read ends after 120 s.

## Interface

- Unix socket `$XDG_RUNTIME_DIR/com.riangle.nimbra/copied-mail`, owned by Email Client. The request is the link as pasted and a newline; the reply is one JSON object with `email` or `error`.
- Pi Desktop does not start Email Client.
- Emails are kept in private directories (`0700`, files `0600`) under `~/.local/state/pi-desktop/emails`. Pi Desktop does not delete them, because a local session reads them there.
