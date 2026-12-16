# Project vault references

Kitweft stores reference names and service profile bindings in `~/.kitweft/vault/`. Secret bytes stay in the operating system credential store. The desktop Vault page displays names and whether each value is present. It never accepts or displays a secret value.

## Add a secret

1. In the Vault page, register an uppercase variable name such as `DATABASE_URL`.
2. In a terminal, enter the value without echoing it and pipe it into `kitweft-vault PROJECT store DATABASE_URL`. The CLI refuses direct terminal input. The value is never placed in a command argument or temporary file.
3. Refresh Vault, choose a detected service profile and bind the reference to it.
4. Review the profile and bound variable names before confirming each launch. The service receives the values as environment variables. Kitweft disables terminal input and output for protected launches. The service may still write to its own log files.

For example in zsh or bash, after building the CLI, enter a value with hidden input.

```sh
cargo run --locked -p kitweft-core --bin kitweft-vault -- "$PWD" register DATABASE_URL
read -rs KITWEFT_SECRET
printf %s "$KITWEFT_SECRET" | cargo run --quiet --locked -p kitweft-core --bin kitweft-vault -- "$PWD" store DATABASE_URL
unset KITWEFT_SECRET
```

The `register` step can also be done in the Vault page. Avoid putting a literal secret in a shell command, process argument, issue, chat or project file. `list` shows names and presence. `remove NAME --yes` removes the stored value and its reference.

## Supported credential stores

- macOS uses [Security generic password items](https://developer.apple.com/documentation/security/item-class-keys-and-values) through native Security and CoreFoundation calls.
- Windows uses [Credential Manager generic credentials](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw) for the current user. Windows limits a credential value to 2,560 bytes.
- Linux uses [secret-tool](https://manpages.debian.org/trixie/libsecret-tools/secret-tool.1.en.html) with the value on standard input. A Secret Service provider and an unlocked session are required.

The metadata uses a project path fingerprint to scope names. It contains no secret values. Services share the current user's OS account, so trusted commands that can access that account may also access credentials. Do not bind secrets to an untrusted project or command.

## Verification boundary

The repository tests use an in-memory credential store and a temporary metadata file. The CLI help test accesses no credential store. Native keychain operations, platform prompts, service launch and recovery on a new machine require separate device checks. Cross-target cargo check does not prove linking or runtime behavior.

## Protected service launches

The review binds the canonical project, detected profile, names and local launch settings. Kitweft rechecks these before looking up bound values and once more before starting the service. Changing a binding, manifest or recognized startup configuration requires another review. This does not freeze all source files or transitive dependencies. Run only trusted code.

The service inherits a restricted set of runtime paths and approved bindings. Kitweft does not attach a terminal to protected services. Standard input, output and error go to null devices, so interactive commands cannot be used. Stop remains available. Keep service logs and network access in mind, since application code can copy values elsewhere.

On Windows, Kitweft builds a [sorted Unicode environment block](https://learn.microsoft.com/en-us/windows/win32/procthread/changing-environment-variables) and uses a [restricted handle list](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute) for the null device. The child joins an owned job before it starts running. The app requires UTF-8 values without NUL and caps the block at 32,767 UTF-16 units. Unrepresentable or oversized input aborts launch. The Windows-specific runtime test needs a Windows runner.
