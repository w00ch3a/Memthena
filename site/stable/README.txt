Memthena update channel "stable".

update-manifest.json          signed list of the latest release files (sha256 + size)
update-manifest.json.minisig  minisign (Ed25519) signature of that exact file
<version>/                    release archives; never edited after publishing

The Memthena CLI fetches only these files, and only when you run
`llm-brain update check` or `llm-brain update apply`. See the README section
"Updates" in the Memthena repository for exactly what is sent and stored.
