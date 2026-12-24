# Reporting a security issue

Please keep sensitive details out of public issues, pull requests and discussions.

1. Open the repository’s [Security tab](https://github.com/StanleyJohnss/helix/security). If **Report a vulnerability** is available, use it to send a private report.
2. If the button is missing and you already have a private channel with the maintainer, use that channel. Otherwise, [open a blank issue](https://github.com/StanleyJohnss/helix/issues/new) titled **Private contact requested**. Ask for a private channel without describing the vulnerability.

In private, include the commit or build number, macOS version, affected feature, expected behavior and what happened. A short reproduction with disposable data helps. Never send credentials, signing keys, browser profiles, real messages or the Helix data directory.

## Running Helix

Helix is in development. Use the latest `main` to check a fix. The [desktop guide](desktop/README.md#isolated-checks) explains how to test with a separate profile and simulated provider.

Treat project instructions, scripts and configured MCP servers as code you are choosing to run. Working copies help review edits. Commands can still reach other files and the network with your Mac account’s permissions. The [user guide](macos/UI/README.md#first-use) covers setup and access.
