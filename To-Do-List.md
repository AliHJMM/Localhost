# Localhost To-Do List

---

## Phase A — Boot a Heartbeat (no HTTP yet)

- [✅] **Create the repo skeleton**
- [✅] **Open a TCP listener (non-blocking)**
- [✅] **Add a single epoll event loop**

---

## Phase B — Accept & Echo

- [✅] **Accept clients via epoll**
- [✅] **Per-connection state (hashmap)**
- [✅] **Read loop**
- [✅] **Write path**

---

## Phase C — Turn into HTTP

- [✅] **Detect end of headers (`\r\n\r\n`)**
- [✅] **Parse request line + headers**
- [✅] **Respond with fixed 200 OK**

---

## Phase D — Useful Server

- [✅] **Router (hardcoded) + static files**
- [ ] **Connection reuse (keep-alive)**
- [ ] **Timeouts**
- [ ] **Error pages**
- [ ] **Logging + counters**

---

## Phase E — Polish Core

- [ ] **Small body handling (POST)**
- [ ] **Chunked transfer decoding**
- [ ] **Back-pressure guard**

---

## Quick Self-Tests

- [ ] **Raw socket:** `nc` or `telnet`.
- [ ] **Basic HTTP:** `curl -i /` and `/missing`.
- [ ] **Keep-alive:** two `curl` requests over one connection.
- [ ] **Slow client:** `curl --limit-rate 5k -T bigfile ...`.

---
