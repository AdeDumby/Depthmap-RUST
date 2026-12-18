# rustweb

A small HTTP/1.0 and HTTP/1.1 server written without a web framework.
The `rustweb` library does the work; the binary only loads the configuration.

```sh
cargo run                 # uses config.toml, http://127.0.0.1:8080
cargo run -- other.toml
cargo test                # unit, integration and doc tests
cargo doc --open
```

Run it from this folder: relative paths in the configuration start from the
working directory.

- `GET`, `HEAD` and `POST`, keep-alive, one thread per connection.
- Static files from `root`, with single `Range` requests (206).
- `.md` files are converted to HTML. `.hbs` files are Handlebars templates that
  see `{{method}}`, `{{path}}`, `{{query.x}}` and `{{form.x}}`. Try `/hello.hbs`.
- `POST /upload` saves files into the uploads folder. Try `/upload.html`.
- `/cgi-bin/<name>` runs a program (CGI). Try `/cgi-bin/hello.py` (needs Python).
- `/stats` returns request and error counts as JSON.
- Requests are logged to `log_file`.

Uploads and CGI have no authentication: keep the server on `127.0.0.1`.

To add a resource type, implement `converter::Converter` and call
`Server::register_converter`.

Limits: HTTP support is partial, there is no cap on the number of connections
or on the total size of uploads, files and bodies are held in memory, and a CGI
timeout stops the program but not processes it started.
