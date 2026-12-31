# rathole

![rathole-logo](./docs/img/rathole-logo.png)

[![GitHub stars](https://img.shields.io/github/stars/rapiz1/rathole)](https://github.com/rapiz1/rathole/stargazers)
[![GitHub release (latest SemVer)](https://img.shields.io/github/v/release/rapiz1/rathole)](https://github.com/rapiz1/rathole/releases)
![GitHub Workflow Status (branch)](https://img.shields.io/github/actions/workflow/status/rapiz1/rathole/rust.yml?branch=main)
[![GitHub all releases](https://img.shields.io/github/downloads/rapiz1/rathole/total)](https://github.com/rapiz1/rathole/releases)
[![Docker Pulls](https://img.shields.io/docker/pulls/rapiz1/rathole)](https://hub.docker.com/r/rapiz1/rathole)
[![Join the chat at https://gitter.im/rapiz1/rathole](https://badges.gitter.im/rapiz1/rathole.svg)](https://gitter.im/rapiz1/rathole?utm_source=badge&utm_medium=badge&utm_campaign=pr-badge&utm_content=badge)

[English](README.md) | [简体中文](README-zh.md)

A secure, stable and high-performance reverse proxy for NAT traversal, written in Rust

rathole, like [frp](https://github.com/fatedier/frp) and [ngrok](https://github.com/inconshreveable/ngrok), can help to expose the service on the device behind the NAT to the Internet, via a server with a public IP.

<!-- TOC -->

- [rathole](#rathole)
  - [Features](#features)
  - [Quickstart](#quickstart)
  - [Configuration](#configuration)
    - [Logging](#logging)
    - [Tuning](#tuning)
  - [Web Management UI](#web-management-ui)
  - [Client GUI](#client-gui)
  - [Run as a system service](#run-as-a-system-service)
  - [Troubleshooting](#troubleshooting)
  - [Benchmark](#benchmark)
  - [Planning](#planning)

<!-- /TOC -->

## Features

- **High Performance** Much higher throughput can be achieved than frp, and more stable when handling a large volume of connections. See [Benchmark](#benchmark)
- **Low Resource Consumption** Consumes much fewer memory than similar tools. See [Benchmark](#benchmark). [The binary can be](docs/build-guide.md) **as small as ~500KiB** to fit the constraints of devices, like embedded devices as routers.
- **Security** Tokens of services are mandatory and service-wise. The server and clients are responsible for their own configs. With the optional Noise Protocol, encryption can be configured at ease. No need to create a self-signed certificate! TLS is also supported.
- **Hot Reload** Services can be added or removed dynamically by hot-reloading the configuration file.
- **Web Management UI** The server ships with a built-in web UI to watch the services, the traffic and to edit the configuration. See [Web Management UI](#web-management-ui)
- **Client GUI** A native desktop GUI is available to configure and run the client without touching TOML files. See [Client GUI](#client-gui)

## Quickstart

A full-powered `rathole` can be obtained from the [release](https://github.com/rapiz1/rathole/releases) page. Or [build from source](docs/build-guide.md) **for other platforms and minimizing the binary**. A [Docker image](https://hub.docker.com/r/rapiz1/rathole) is also available.

The usage of `rathole` is very similar to frp. If you have experience with the latter, then the configuration is very easy for you. The only difference is that configuration of a service is split into the client side and the server side, and a token is mandatory.

To use `rathole`, you need a server with a public IP, and a device behind the NAT, where some services that need to be exposed to the Internet.

Assuming you have a NAS at home behind the NAT, and want to expose its ssh service to the Internet:

1. On the server which has a public IP

Create `server.toml` with the following content and accommodate it to your needs.

```toml
# server.toml
[server]
bind_addr = "0.0.0.0:2333" # `2333` specifies the port that rathole listens for clients

[server.services.my_nas_ssh]
token = "use_a_secret_that_only_you_know" # Token that is used to authenticate the client for the service. Change to an arbitrary value.
bind_addr = "0.0.0.0:5202" # `5202` specifies the port that exposes `my_nas_ssh` to the Internet
```

Then run:

```bash
./rathole server.toml
```

2. On the host which is behind the NAT (your NAS)

Create `client.toml` with the following content and accommodate it to your needs.

```toml
# client.toml
[client]
remote_addr = "myserver.com:2333" # The address of the server. The port must be the same with the port in `server.bind_addr`

[client.services.my_nas_ssh]
token = "use_a_secret_that_only_you_know" # Must be the same with the server to pass the validation
local_addr = "127.0.0.1:22" # The address of the service that needs to be forwarded
```

Then run:

```bash
./rathole client.toml
```

3. Now the client will try to connect to the server `myserver.com` on port `2333`, and any traffic to `myserver.com:5202` will be forwarded to the client's port `22`.

So you can `ssh myserver.com:5202` to ssh to your NAS.

To run `rathole` run as a background service on Linux, checkout the [systemd examples](./examples/systemd).

## Configuration

`rathole` can automatically determine to run in the server mode or the client mode, according to the content of the configuration file, if only one of `[server]` and `[client]` block is present, like the example in [Quickstart](#quickstart).

But the `[client]` and `[server]` block can also be put in one file. Then on the server side, run `rathole --server config.toml` and on the client side, run `rathole --client config.toml` to explicitly tell `rathole` the running mode.

Before heading to the full configuration specification, it's recommend to skim [the configuration examples](./examples) to get a feeling of the configuration format.

See [Transport](./docs/transport.md) for more details about encryption and the `transport` block.

Here is the full configuration specification:

```toml
[client]
remote_addr = "example.com:2333" # Necessary. The address of the server
default_token = "default_token_if_not_specify" # Optional. The default token of services, if they don't define their own ones
heartbeat_timeout = 40 # Optional. Set to 0 to disable the application-layer heartbeat test. The value must be greater than `server.heartbeat_interval`. Default: 40 seconds
retry_interval = 1 # Optional. The interval between retry to connect to the server. Default: 1 second

[client.transport] # The whole block is optional. Specify which transport to use
type = "tcp" # Optional. Possible values: ["tcp", "tls", "noise"]. Default: "tcp"

[client.transport.tcp] # Optional. Also affects `noise` and `tls`
proxy = "socks5://user:passwd@127.0.0.1:1080" # Optional. The proxy used to connect to the server. `http` and `socks5` is supported.
nodelay = true # Optional. Determine whether to enable TCP_NODELAY, if applicable, to improve the latency but decrease the bandwidth. Default: true
keepalive_secs = 20 # Optional. Specify `tcp_keepalive_time` in `tcp(7)`, if applicable. Default: 20 seconds
keepalive_interval = 8 # Optional. Specify `tcp_keepalive_intvl` in `tcp(7)`, if applicable. Default: 8 seconds

[client.transport.tls] # Necessary if `type` is "tls"
trusted_root = "ca.pem" # Necessary. The certificate of CA that signed the server's certificate
hostname = "example.com" # Optional. The hostname that the client uses to validate the certificate. If not set, fallback to `client.remote_addr`

[client.transport.noise] # Noise protocol. See `docs/transport.md` for further explanation
pattern = "Noise_NK_25519_ChaChaPoly_BLAKE2s" # Optional. Default value as shown
local_private_key = "key_encoded_in_base64" # Optional
remote_public_key = "key_encoded_in_base64" # Optional

[client.transport.websocket] # Necessary if `type` is "websocket"
tls = true # If `true` then it will use settings in `client.transport.tls`

[client.services.service1] # A service that needs forwarding. The name `service1` can change arbitrarily, as long as identical to the name in the server's configuration
type = "tcp" # Optional. The protocol that needs forwarding. Possible values: ["tcp", "udp"]. Default: "tcp"
token = "whatever" # Necessary if `client.default_token` not set
local_addr = "127.0.0.1:1081" # Necessary. The address of the service that needs to be forwarded
nodelay = true # Optional. Override the `client.transport.nodelay` per service
retry_interval = 1 # Optional. The interval between retry to connect to the server. Default: inherits the global config

[client.services.service2] # Multiple services can be defined
local_addr = "127.0.0.1:1082"

[server]
bind_addr = "0.0.0.0:2333" # Necessary. The address that the server listens for clients. Generally only the port needs to be change.
default_token = "default_token_if_not_specify" # Optional
heartbeat_interval = 30 # Optional. The interval between two application-layer heartbeat. Set to 0 to disable sending heartbeat. Default: 30 seconds

[server.transport] # Same as `[client.transport]`
type = "tcp"

[server.transport.tcp] # Same as the client
nodelay = true
keepalive_secs = 20
keepalive_interval = 8

[server.transport.tls] # Necessary if `type` is "tls"
pkcs12 = "identify.pfx" # Necessary. pkcs12 file of server's certificate and private key
pkcs12_password = "password" # Necessary. Password of the pkcs12 file

[server.transport.noise] # Same as `[client.transport.noise]`
pattern = "Noise_NK_25519_ChaChaPoly_BLAKE2s"
local_private_key = "key_encoded_in_base64"
remote_public_key = "key_encoded_in_base64"

[server.transport.websocket] # Necessary if `type` is "websocket"
tls = true # If `true` then it will use settings in `server.transport.tls`

[server.services.service1] # The service name must be identical to the client side
type = "tcp" # Optional. Same as the client `[client.services.X.type]
token = "whatever" # Necessary if `server.default_token` not set
bind_addr = "0.0.0.0:8081" # Necessary. The address of the service is exposed at. Generally only the port needs to be change.
nodelay = true # Optional. Same as the client

[server.services.service2]
bind_addr = "0.0.0.1:8082"

[server.web] # Optional. The web management UI is disabled if this block is absent
bind_addr = "127.0.0.1:2334" # Necessary. The address the web UI listens at
username = "admin" # Necessary. The username used to sign in
password = "change_me" # Necessary. The password used to sign in

[server.web.tls] # Optional. Serve the UI over HTTPS if present
pkcs12 = "identity.pfx" # Necessary. pkcs12 file of the certificate and private key
pkcs12_password = "password" # Necessary. Password of the pkcs12 file
```

### Logging

`rathole`, like many other Rust programs, use environment variables to control the logging level. `info`, `warn`, `error`, `debug`, `trace` are available.

```shell
RUST_LOG=error ./rathole config.toml
```

will run `rathole` with only error level logging.

If `RUST_LOG` is not present, the default logging level is `info`.

### Tuning

From v0.4.7, rathole enables TCP_NODELAY by default, which should benefit the latency and interactive applications like rdp, Minecraft servers. However, it slightly decreases the bandwidth.

If the bandwidth is more important, TCP_NODELAY can be opted out with `nodelay = false`.

## Web Management UI

The server can serve a small web UI to watch and manage the services at runtime. It's compiled in by default (the `web` feature) and is enabled by adding a `[server.web]` block to the configuration:

```toml
[server.web]
bind_addr = "127.0.0.1:2334"
username = "admin"
password = "change_me"
```

Restart the server, then open `http://127.0.0.1:2334/` and sign in with the credentials above. The UI provides:

- An overview of the uptime, the transport and the accumulated traffic
- The list of services with their connection state, active/total connections and traffic counters
- Adding, editing and removing services
- A configuration editor with validation
- An account page to change the username and the password

All the changes are applied by rewriting the configuration file, so they rely on [hot-reload](#configuration) to take effect without a restart. Note that the file is rewritten in a normalized form: **comments and the original formatting are not preserved**.

The UI is protected by a session cookie, and HTTP basic auth is still accepted for scripts and API clients. It can rewrite the configuration file, so only expose `server.web.bind_addr` to a trusted network, or put it behind the optional TLS block (or a TLS-terminating reverse proxy).

## Client GUI

A native desktop GUI for the client is built as a separate binary, `rathole-gui`. It's not enabled by default. Build it with:

```bash
cargo build --release --features gui
```

Then run it with the path to a client configuration file:

```bash
./rathole-gui client.toml
```

The GUI allows to edit every field of `[client]`, manage the services and the transport, start and stop the client, and watch its logs. The configuration is validated before being written, and an existing `[server]` block in the same file is preserved.

The `Install service` button writes the current configuration and installs the GUI binary as a system service that starts on boot, without opening a window. Once installed, the same button becomes `Uninstall service`. On Windows, run the GUI as an administrator to install or remove the service.

Pre-built binaries are attached to the [release](https://github.com/rapiz1/rathole/releases) page.

## Run as a system service

`rathole` can install itself as a system service that starts on boot:

```bash
sudo ./rathole --server server.toml --install-service
```

On Windows, run the same command from an elevated prompt. The service can be customized and removed with:

```bash
./rathole --uninstall-service --service-name rathole
```

What is installed:

- Linux: a systemd unit in `/etc/systemd/system/<name>.service`, enabled with `systemctl enable --now`
- macOS: a launchd daemon in `/Library/LaunchDaemons/io.rathole.<name>.plist`, loaded with `launchctl`
- Windows: a Windows service with the automatic start type. Its logs are written to `%ProgramData%
athole\<name>.log`

## Troubleshooting

### The client keeps reporting `Failed to connect` / `Connection refused`

`client.remote_addr` must be the address of the **control port of the server**, that is `server.bind_addr`. It must not be the `bind_addr` of a service:

```toml
[server]
bind_addr = "0.0.0.0:2333" # <- the client connects here

[server.services.my_nas_ssh]
bind_addr = "0.0.0.0:5202" # <- exposed to the visitors, not used by the client
```

A service port is only bound after the client's control channel is established, so connecting to it directly is refused. The client logs a hint when this happens.

If the address is correct, check that:

- The server is running. Its log contains `Listening at 0.0.0.0:<port>` for the control port.
- The control port is reachable from the client, e.g. `telnet <server> <port>` or `nc -vz <server> <port>`. Open it in the firewall or in the security group of the cloud provider.
- The server is not bound to `127.0.0.1` if the client is remote.
- `client.transport` matches the transport of the server (both `tcp`, both `tls`, ...).

### `Authentication failed: <service>`

The `token` of the service is different on the two sides, or the service name does not match exactly. Remember that `server.default_token` and `client.default_token` are only used when the service does not define its own token.

### The service is online but the forwarded port does not work

- Check `client.services.<name>.local_addr`: it must be reachable **from the machine that runs the client**.
- Check `server.services.<name>.bind_addr`: it is the port that the visitors connect to on the server.
- The service names and types must be identical on both sides.

## Benchmark

rathole has similar latency to [frp](https://github.com/fatedier/frp), but can handle a more connections, provide larger bandwidth, with less memory usage.

For more details, see the separate page [Benchmark](./docs/benchmark.md).

**However, don't take it from here that `rathole` can magically make your forwarded service faster several times than before.** The benchmark is done on local loopback, indicating the performance when the task is cpu-bounded. One can gain quite a improvement if the network is not the bottleneck. Unfortunately, that's not true for many users. In that case, the main benefit is lower resource consumption, while the bandwidth and the latency may not improved significantly.

![http_throughput](./docs/img/http_throughput.svg)
![tcp_bitrate](./docs/img/tcp_bitrate.svg)
![udp_bitrate](./docs/img/udp_bitrate.svg)
![mem](./docs/img/mem-graph.png)

## Planning

- [x] Web management UI for the server
- [x] GUI for the client

[Out of Scope](./docs/out-of-scope.md) lists features that are not planned to be implemented and why.
