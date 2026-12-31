# rathole

![rathole-logo](./docs/img/rathole-logo.png)

[![GitHub stars](https://img.shields.io/github/stars/rapiz1/rathole)](https://github.com/rapiz1/rathole/stargazers)
[![GitHub release (latest SemVer)](https://img.shields.io/github/v/release/rapiz1/rathole)](https://github.com/rapiz1/rathole/releases)
![GitHub Workflow Status (branch)](https://img.shields.io/github/actions/workflow/status/rapiz1/rathole/rust.yml?branch=main)
[![GitHub all releases](https://img.shields.io/github/downloads/rapiz1/rathole/total)](https://github.com/rapiz1/rathole/releases)
[![Docker Pulls](https://img.shields.io/docker/pulls/rapiz1/rathole)](https://hub.docker.com/r/rapiz1/rathole)

[English](README.md) | [简体中文](README-zh.md)

安全、稳定、高性能的内网穿透工具，用 Rust 语言编写

rathole，类似于 [frp](https://github.com/fatedier/frp) 和 [ngrok](https://github.com/inconshreveable/ngrok)，可以让 NAT 后的设备上的服务通过具有公网 IP 的服务器暴露在公网上。

<!-- TOC -->

- [rathole](#rathole)
  - [Features](#features)
  - [Quickstart](#quickstart)
  - [Configuration](#configuration)
    - [Logging](#logging)
    - [Tuning](#tuning)
  - [Web 管理界面](#web-管理界面)
  - [客户端 GUI](#客户端-gui)
  - [安装为系统服务](#安装为系统服务)
  - [常见问题排查](#常见问题排查)
  - [Benchmark](#benchmark)
  - [Development Status](#development-status)

<!-- /TOC -->

## Features

- **高性能** 具有更高的吞吐量，高并发下更稳定。见[Benchmark](#benchmark)
- **低资源消耗** 内存占用远低于同类工具。见[Benchmark](#benchmark)。[二进制文件最小](docs/build-guide.md)可以到 **~500KiB**，可以部署在嵌入式设备如路由器上。
- **安全性** 每个服务单独强制鉴权。Server 和 Client 负责各自的配置。使用 Noise Protocol 可以简单地配置传输加密，而不需要自签证书。同时也支持 TLS。
- **热重载** 支持配置文件热重载，动态修改端口转发服务。
- **Web 管理界面** 服务端内置 Web 管理界面，可以查看服务状态与流量，并直接编辑配置。见 [Web 管理界面](#web-管理界面)
- **客户端 GUI** 提供原生桌面 GUI，无需手动编辑 TOML 即可配置并运行客户端。见 [客户端 GUI](#客户端-gui)

## Quickstart

一个全功能的 `rathole` 可以从 [release](https://github.com/rapiz1/rathole/releases) 页面下载。或者 [从源码编译](docs/build-guide.md) **获取其他平台和最小化的二进制文件**。

`rathole` 的使用和 frp 非常类似，如果你有后者的使用经验，那配置对你来说非常简单，区别只是转发服务的配置分离到了服务端和客户端，并且必须要设置 token。

使用 rathole 需要一个有公网 IP 的服务器，和一个在 NAT 或防火墙后的设备，其中有些服务需要暴露在互联网上。

假设你在家里的 NAT 后面有一个 NAS，并且想把它的 ssh 服务暴露在公网上：

1. 在有一个公网 IP 的服务器上

创建 `server.toml`，内容如下，并根据你的需要调整。

```toml
# server.toml
[server]
bind_addr = "0.0.0.0:2333" # `2333` 配置了服务端监听客户端连接的端口

[server.services.my_nas_ssh]
token = "use_a_secret_that_only_you_know" # 用于验证的 token
bind_addr = "0.0.0.0:5202" # `5202` 配置了将 `my_nas_ssh` 暴露给互联网的端口
```

然后运行:

```bash
./rathole server.toml
```

2. 在 NAT 后面的主机（你的 NAS）上

创建 `client.toml`，内容如下，并根据你的需要进行调整。

```toml
# client.toml
[client]
remote_addr = "myserver.com:2333" # 服务器的地址。端口必须与 `server.bind_addr` 中的端口相同。
[client.services.my_nas_ssh]
token = "use_a_secret_that_only_you_know" # 必须与服务器相同以通过验证
local_addr = "127.0.0.1:22" # 需要被转发的服务的地址
```

然后运行：

```bash
./rathole client.toml
```

3. 现在 `rathole` 客户端会连接运行在 `myserver.com:2333`的 `rathole` 服务器，任何到 `myserver.com:5202` 的流量将被转发到客户端所在主机的 `22` 端口。

所以你可以 `ssh myserver.com:5202` 来 ssh 到你的 NAS。

[Systemd examples](./examples/systemd) 中提供了一些让 `rathole` 在 Linux 上作为后台服务运行的配置示例。

## Configuration

如果只有一个 `[server]` 和 `[client]` 块存在的话，`rathole` 可以根据配置文件的内容自动决定在服务器模式或客户端模式下运行，就像 [Quickstart](#quickstart) 中的例子。

但 `[client]` 和 `[server]` 块也可以放在一个文件中。然后在服务器端，运行 `rathole --server config.toml`。在客户端，运行 `rathole --client config.toml` 来明确告诉 `rathole` 运行模式。

**推荐首先查看 [examples](./examples) 中的配置示例来快速理解配置格式**，如果有不清楚的地方再查阅完整配置格式。

关于如何配置 Noise Protocol 和 TLS 来进行加密传输，参见 [Transport](./docs/transport.md)。

下面是完整的配置格式。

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
nodelay = true # Optional. Override the `client.transport.nodelay` per service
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
nodelay = true # Optional. Determine whether to enable TCP_NODELAY for data transmission, if applicable, to improve the latency but decrease the bandwidth. Default: true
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

[server.web] # Optional. 不配置则关闭 Web 管理界面
bind_addr = "127.0.0.1:2334" # Necessary. Web 管理界面监听的地址
username = "admin" # Necessary. 登录用户名
password = "change_me" # Necessary. 登录密码

[server.web.tls] # Optional. 配置后使用 HTTPS 提供服务
pkcs12 = "identity.pfx" # Necessary. 证书与私钥的 pkcs12 文件
pkcs12_password = "password" # Necessary. pkcs12 文件的密码
```

### Logging

`rathole`，像许多其他 Rust 程序一样，使用环境变量来控制日志级别。

支持的 Logging Level 有 `info`, `warn`, `error`, `debug`, `trace`

比如将日志级别设置为 `error`:

```shell
RUST_LOG=error ./rathole config.toml
```

如果 `RUST_LOG` 不存在，默认的日志级别是 `info`。

### Tuning

从 v0.4.7 开始, rathole 默认启用 TCP_NODELAY。这能够减少延迟并使交互式应用受益，比如 RDP，Minecraft 服务器。但它会减少一些带宽。

如果带宽更重要，比如网盘类应用，TCP_NODELAY 仍然可以通过配置 `nodelay = false` 关闭。

## Web 管理界面

服务端可以提供一个轻量的 Web 管理界面，用于在运行时查看和管理各个服务。该功能默认编译进二进制（`web` feature），只需在配置中添加 `[server.web]` 块即可启用：

```toml
[server.web]
bind_addr = "127.0.0.1:2334"
username = "admin"
password = "change_me"
```

重启服务端后，打开 `http://127.0.0.1:2334/`，使用上面的用户名和密码登录。界面提供：

- 运行时间、传输层与累计流量概览
- 服务列表，包含连接状态、当前/累计连接数与流量统计
- 添加、修改、删除服务
- 带校验的配置文件编辑器
- 账号页面，可修改用户名与密码

所有修改都是通过重写配置文件完成的，因此依赖 [热重载](#configuration) 在不重启的情况下生效。注意配置文件会被重写为规范格式，**注释和原有排版不会保留**。

界面使用会话 Cookie 保护，同时仍然接受 HTTP Basic Auth 以便脚本调用。由于它可以改写配置文件，请只在可信网络中暴露 `server.web.bind_addr`，或配置可选的 TLS 块（也可以在前面放一层 TLS 反向代理）。

## 客户端 GUI

客户端提供了一个原生桌面 GUI，作为单独的二进制 `rathole-gui` 发布，默认不编译。编译方式：

```bash
cargo build --release --features gui
```

运行时传入客户端配置文件的路径：

```bash
./rathole-gui client.toml
```

GUI 可以编辑 `[client]` 的所有字段、管理服务与传输层、启动/停止客户端，并实时查看日志。配置在写入前会经过校验，同一文件中已有的 `[server]` 块会被原样保留。

界面上的 `Install service` 按钮会先保存当前配置，再把 GUI 程序安装为开机自启的系统服务（服务模式下不打开窗口）。安装完成后按钮会变成 `Uninstall service`，再次点击即可卸载。Windows 上需要以管理员身份运行 GUI 才能安装或卸载服务。

预编译的二进制文件会随 [release](https://github.com/rapiz1/rathole/releases) 页面一起发布。

## 安装为系统服务

`rathole` 可以把自身安装为开机自启的系统服务：

```bash
sudo ./rathole --server server.toml --install-service
```

Windows 上请以管理员身份运行同样的命令。卸载方式：

```bash
./rathole --uninstall-service --service-name rathole
```

各平台的安装内容：

- Linux：`/etc/systemd/system/<name>.service`，并通过 `systemctl enable --now` 启用
- macOS：`/Library/LaunchDaemons/io.rathole.<name>.plist`，通过 `launchctl` 加载
- Windows：自动启动类型的 Windows 服务，日志写入 `%ProgramData%
athole\<name>.log`

## 常见问题排查

### 客户端一直报 `Failed to connect` / `Connection refused`

`client.remote_addr` 必须填写**服务端控制端口的地址**，也就是 `server.bind_addr`，不能填某个服务的 `bind_addr`：

```toml
[server]
bind_addr = "0.0.0.0:2333" # <- 客户端连这里

[server.services.my_nas_ssh]
bind_addr = "0.0.0.0:5202" # <- 给访问者用的端口，客户端不连这里
```

服务的监听端口是在客户端的控制通道建立之后才创建的，所以直接连它会得到 `Connection refused`（Windows 上是 `os error 10061`）。出现这种情况时客户端会在日志里打印提示。

如果地址没填错，请依次检查：

- 服务端是否在运行，日志里是否有控制端口的 `Listening at 0.0.0.0:<port>`
- 控制端口从客户端是否可达，例如 `telnet <服务器> <端口>` 或 `nc -vz <服务器> <端口>`；云服务器的安全组 / 防火墙需要放行
- 客户端在远程时，服务端不能只监听 `127.0.0.1`
- 两端的 `transport` 是否一致（同为 `tcp`、同为 `tls` 等）

### `Authentication failed: <service>`

两端该服务的 `token` 不一致，或服务名不完全相同。注意 `server.default_token` / `client.default_token` 只在服务自己没有配置 token 时生效。

### 服务显示在线，但转发端口不通

- 检查 `client.services.<name>.local_addr`：必须是**运行客户端的那台机器**能访问到的地址
- 检查 `server.services.<name>.bind_addr`：这是访问者在服务端连接的端口
- 两端的服务名与类型必须一致

## Benchmark

rathole 的延迟与 [frp](https://github.com/fatedier/frp) 相近，在高并发情况下表现更好，能提供更大的带宽，内存占用更少。

关于测试进行的更多细节，参见单独页面 [Benchmark](./docs/benchmark.md)。

**但是，不要从这里得出结论，`rathole` 能让内网转发出来的服务快上数倍。** Benchmark 是在本地回环上进行的，其结果说明了任务受 CPU 限制时的结果。当用户的网络不是瓶颈时，用户能得到很大的提升。但是，对很多用户来说并不是这样。在这种情况下，`rathole` 能带来的主要好处是更少的资源占用，而带宽和延迟不一定有显著的改善。

![http_throughput](./docs/img/http_throughput.svg)
![tcp_bitrate](./docs/img/tcp_bitrate.svg)
![udp_bitrate](./docs/img/udp_bitrate.svg)
![mem](./docs/img/mem-graph.png)

## Development Status

`rathole` 正在积极开发中

- [x] 支持 TLS
- [x] 支持 UDP
- [x] 热重载
- [x] 服务端 Web 管理界面
- [x] 客户端 GUI

[Out of Scope](./docs/out-of-scope.md) 列举了没有计划开发的特性并说明了原因。
