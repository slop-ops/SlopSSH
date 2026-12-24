# Security policy

SlopSSH is in development. Only the latest code on `main` receives fixes.

## Report a vulnerability privately

Use GitHub **private vulnerability reporting**: the repository's **Security** tab,
**Report a vulnerability**.

> Maintainers: this has to be enabled under **Settings → Code security →
> Private vulnerability reporting**. It has not been confirmed as enabled. Until
> the button is there, do not put details in a public issue; open an issue that
> only asks for a private contact.

Report privately anything that could expose credentials or keys, accept a wrong
server identity, send input or commands to the wrong host, lose or overwrite
files, or run code from a server, an imported file or a plugin.

## What to include

The version or commit, operating system, install method, server software, the
steps, what you expected and what happened. A reproduction against a throwaway
server is best.

## Redact before sending

Remove, from text, logs and screenshots:

- passwords, passphrases, one-time codes, tokens and private keys;
- host names, IP addresses, user names and file paths that identify people or
  systems (replace them consistently, for example `host-a`);
- terminal output and file contents that are not needed to show the problem.

Never attach `credentials.json`, `known_hosts`, private keys or your whole
configuration directory. `sessions.json` and session exports name your hosts and
users. SlopSSH is not meant to log terminal content or secrets, but read a log
before attaching it, and report it if you find either.
