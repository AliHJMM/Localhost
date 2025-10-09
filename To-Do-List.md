# Localhost To-Do List

---

## Phase H — HTTP Methods & Semantics

- [✅] **Methods whitelist** per route → `405 Method Not Allowed` + `Allow`
- [✅] **DELETE** support (file under route root; 204/200 or 404/403)
- [✅] **HEAD** sends real `Content-Length` (no body) to mirror GET
- [✅] **Status correctness** audit (conflicts: CL vs TE → 400, etc.)

---

## Phase I — File Uploads

- [✅] **multipart/form-data** parsing (single file first, then multi)
- [✅] **Write to upload dir** under route root
- [✅] **Enforce `client_max_body_size`** (413) and per-part limits
- [✅] **Return 201 Created** (simple JSON/HTML response)

---

## Phase J — Cookies & Sessions

- [✅] **Set-Cookie `sid=<uuid>`** (HttpOnly, Path=/)
- [✅] **In-memory session store** (HashMap: sid → data/last_seen)
- [✅] **Parse `Cookie:`** to restore session; basic demo endpoint

---

## Phase K — Routing Extras

- [ ] **Directory listing** (toggle on route)
- [ ] **Redirects** (301/302 via route config)
- [ ] **Default index** per route (already basic; wire to config)
- [ ] **Path normalization** (reject `..`, collapse `//`, etc.)

---

## Phase L — CGI (at least one)

- [ ] **Choose one** (e.g., `.py` via `python3`)
- [ ] **Fork/exec** child only for CGI routes
- [ ] **Env vars:** `REQUEST_METHOD`, `QUERY_STRING`, `CONTENT_LENGTH`, `CONTENT_TYPE`, `PATH_INFO`
- [ ] **Stream body to stdin**, read stdout → emit headers/body
- [ ] **Timeouts & size caps** on CGI execution

---

## Phase M — Testing & Performance

- [ ] **Integration tests** (reqwest): 200/404/405/413/HEAD/DELETE/upload/chunked
- [ ] **siege -b** stress; record availability (≥ 99.5%)
- [ ] **Memory leak checks** / valgrind-like passes (as applicable)
- [ ] **Fuzz header parser** (optional but nice)

---

## Phase N — Security & Hardening (nice-to-have)

- [ ] **Input validation** (header limits, line length caps)
- [ ] **Better logging** levels; rotating logs
- [ ] **Graceful shutdown** (stop accepting; drain conns)
- [ ] **TLS offload story** (doc only or future work)

## Optional RFC Polish (future improvement)

- [ ] Return 431 Request Header Fields Too Large instead of 400 for header overflow
- [ ] Support Expect: 100-continue for large uploads
- [ ] Parse multiple Transfer-Encoding values (e.g., gzip, chunked)

---

## Notes / Commands

- Default run: `cargo run`
- Multi-port: `PORTS=8080,8081 cargo run`
- Stress (own server only): `siege -b http://127.0.0.1:8080/`
