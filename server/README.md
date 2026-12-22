# Kikya sync server

Accounts, devices and synced records in one SQLite file.

    cargo build --release
    KIKYA_LISTEN=127.0.0.1:8787 KIKYA_DB=/var/lib/kikya/sync.db ./target/release/kikya-sync-server

It speaks plain HTTP. Publish it only behind a TLS reverse proxy; the browser
refuses `http://` for anything but this machine. With Caddy (certificates are
automatic):

    sync.example.org {
        request_body {
            max_size 8MB
        }
        reverse_proxy 127.0.0.1:8787
    }

After creating your accounts, restart with `KIKYA_REGISTRATION=closed`.
Back up the database with `sqlite3 sync.db ".backup copy.db"`.

Stored: Argon2id password hashes, SHA-256 hashes of device tokens, and the
synced records **unencrypted**. Whoever runs the server can read them.

Missing: password reset by email (needs SMTP), email verification, per-address
rate limiting (sign-in is limited per account; limit registration in the proxy).
