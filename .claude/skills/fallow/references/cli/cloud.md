# `cloud`: Log In to Fallow Cloud

Requires fallow 3.38.0 or later. Connect this machine to Fallow Cloud without copying a key. `login` runs the device flow: it prints a code and a URL, and after a user approves the code in the dashboard the cloud creates a read-only API key (`fallow_read_k1_`) for that user, organization and machine. The CLI stores the key and never prints it. Agents must not run `login`; only the user may approve it.

```bash
fallow cloud login
fallow cloud login --machine-name build-box
fallow cloud login --key-type live --key-name deploy --key-out ./fallow-live.key
fallow cloud logout
```

| Flag | Description |
|------|-------------|
| `--machine-name <NAME>` | Name of the machine on the key (`login` only). Default: the host name |
| `--key-type <TYPE>` | `read` (default), `live` (uploads), `ingest` (browser beacon) or `server_ingest` (server beacon). Requires fallow 3.58.0 or later |
| `--key-name <NAME>` | Name of the key in the Settings key list, 1 to 64 characters. The cloud adds `(fallow cloud login, <type>)` |
| `--key-out <PATH>` | Write the key to this new file (mode 0600 on Unix) instead of the credential store. Refuses a path that exists. Required for every type except `read` |
| `--api-url <URL>` | Fallow Cloud API base URL. Default: `$FALLOW_API_URL`, else `https://api.fallow.cloud` |

Storage: the OS keychain (service `fallow-cloud`, account = the API base URL; `security` on macOS, `secret-tool` on Linux), else `~/.config/fallow/credentials` (mode 0600). `FALLOW_CREDENTIAL_STORE=file` skips the keychain; `FALLOW_CREDENTIAL_STORE=none` turns stored keys off. `logout` removes the stored key; the key stays valid until you revoke it in Settings.

A `live`, `ingest` or `server_ingest` key goes only to the `--key-out` file; the CLI never stores or prints it. Each type needs an owner approval in the dashboard. With `--format json`, `login` reports `key_type`, and `store: "key_out"` with the path in `key_out`.

Every command that reads a cloud key uses one order: `--api-key` > `$FALLOW_API_KEY` > the keychain > the credentials file.
