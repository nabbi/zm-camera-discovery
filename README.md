# zm-camera-discovery

Finds IP cameras on your network and USB cameras on this machine, and works out how to use them in ZoneMinder:
maker, model, stream addresses, and whether a login works. Runs on Linux, IPv4 only, without root.

Tested with one real USB camera, and so far only with simulated IP cameras.

```sh
cargo build --release    # needs Rust 1.89 and a C compiler
cd target/release

./zm-discover scan --human                      # USB and the attached networks
./zm-discover scan -s 192.168.50.0/24           # only this network
./zm-discover inspect 192.168.1.20              # one address
echo "$PASSWORD" | ./zm-discover scan -u admin  # with your own login
```

Without `--human` it prints one JSON object per line.

**It may try to log in.** A camera that confirms its maker can get that maker's published factory login, with at most
two refusals ever. `--no-factory-logins` turns that off. Scan only networks you are allowed to.

## Documentation

- [Usage](docs/usage.md): networks, USB, logins, ZoneMinder, troubleshooting
- [Output](docs/output.md): the JSON format
- [Calling it from PHP](docs/php.md): running it from a web application safely
- [Development](docs/development.md): code, tests, adding a maker
- [Roadmap](docs/roadmap.md): what isn't built yet
- [Discovery research](docs/discovery-research.md): the protocols and their sources

## Licence

AGPL-3.0-or-later, see [LICENSE](LICENSE).
