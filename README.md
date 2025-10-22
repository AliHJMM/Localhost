# 🦀 Localhost — Minimal Rust Web Server

A high-performance **HTTP/1.1** web server written entirely in **Rust**.  
It leverages **epoll** for concurrency, supports **CGI scripts**, and provides **multi-virtual-host** configuration through simple `.conf` files.  
Built for learning, testing, and performance benchmarking — not just theory.

---

## 🌟 Highlights

- Fully **HTTP/1.1 compliant** (supports keep-alive and close connections)
- **Epoll-driven event loop** for scalable I/O handling
- Serves **static content** (HTML, CSS, JS, images)
- Executes **CGI programs** (Python, Bash, etc.)
- Handles both **chunked** and **content-length** POST bodies
- **Virtual host** support using configuration sections
- Built-in **error responses** (404, 405, 500...)
- Simple **session cookies** for testing (`Set-Cookie: SID=...`)
- Fully **configurable** host, port, and web root
- Proven **stability under load** (>99% uptime in siege tests)

---

## ⚙️ Example Configuration

`server.conf`

```ini
[server "demo"]
host = 127.0.0.1
port = 8080
root = ./sites/demo
index = index.html

[server "broken"]
host = 127.0.0.1
port = 8080
root = ./sites/broken
index = index.html
```

🧠 **Notes:**

- You can define multiple `[server]` blocks for virtual hosts.
- The program prevents duplicated ports and invalid setups automatically.

---

## 🏃 Getting Started

### 1. Build the binary

```bash
cargo build --release
```

### 2. Launch the server

```bash
./target/release/localhost server.conf
```

### 3. Test with cURL

```bash
curl -i http://127.0.0.1:8080/
```

### 4. Test a specific vhost

```bash
curl -i --resolve demo.com:8080:127.0.0.1 http://demo.com:8080/
```

---

## 🧩 Running CGI Scripts

### Using an HTML Form

```html
<form method="POST" action="/py/echo.py">
  <input type="text" name="name" />
  <input type="submit" />
</form>
```

### Using curl (chunked body)

```bash
printf 'hello from chunks\n' | curl -v --http1.1 -X POST --data-binary @- http://127.0.0.1:8080/py/echo.py
```

✅ Works seamlessly with both `Content-Length` and `Transfer-Encoding: chunked`.

---

## 🧠 Test Summary

| Scenario                | Status | Description                |
| ----------------------- | ------ | -------------------------- |
| Static / Dynamic Routes | ✅     | Fully operational          |
| CGI Execution           | ✅     | Tested with Python scripts |
| Multi-vhost Setup       | ✅     | Functions as expected      |
| Duplicate Port Check    | ✅     | Rejected safely            |
| Faulty Config Handling  | ✅     | Isolated gracefully        |
| Load Testing            | ✅     | >99.5% availability        |
| Memory Stability        | ✅     | Constant RSS               |
| Socket Clean-up         | ✅     | No hanging FDs             |

---

## 📈 Siege Benchmark

Command:

```bash
siege -b http://127.0.0.1:8080/
```

Sample output:

```json
{
  "transactions": 3502,
  "availability": 100.0,
  "elapsed_time": 8.78,
  "response_time": 0.06,
  "transaction_rate": 398.86,
  "successful_transactions": 3502,
  "failed_transactions": 0
}
```

---

## 🧪 Testing Tools

- **curl** — Manual HTTP verification
- **siege** — Benchmarking & stress testing
- **top / ps / ss** — Resource and socket monitoring

All tests and results are logged in `audit.md` for verification.

---

## 📜 License

Released under the **MIT License**.  
Intended for **educational use**, research, and performance evaluation.
