// Mock backend state used by unit tests and screenshots. Shapes match
// GET /kestrel/status from the gateway.
const now = Date.UTC(2026, 11, 22, 9, 30, 0);

export const mockStatus = {
  version: "0.6.0",
  upstreams: [
    { url: "https://api.anthropic.com/", reachable:true, connect_ms:24 },
    { url: "https://backup.example.com/", reachable:true, connect_ms:32 },
  ],
  current_upstream:"https://backup.example.com/",
  failover_count:1,
  failovers:[{ time_unix_ms:now-12000, from:"https://api.anthropic.com", to:"https://backup.example.com", reason:"http_503" }],
  uptime_s: 1384,
  config: {
    listen: "127.0.0.1:8787",
    upstream: "https://api.anthropic.com/",
    max_request_bytes: 1048576,
    max_task_requests: 32,
    max_task_input_bytes: 8388608,
    duplicate_window_ms: 2000,
    max_identical_requests: 3,
    max_attempts: 1,
    retries: 0,
  },
  upstream: { reachable: true, target: "api.anthropic.com:443", connect_ms: 18.4, error: null, checked_unix_ms: now },
  latency: { samples: 41, p50_ms: 412.6, p99_ms: 2310.2 },
  tasks: [
    { id: "refactor-42", number: 1, requests: { used: 29, limit: 32, remaining: 3 }, input_bytes: { used: 3120000, limit: 8388608, remaining: 5268608 }, output_bytes: 182340, model_tokens: { input: 812000, output: 41200, total: null } },
    { id: "docs-pass", number: 2, requests: { used: 9, limit: 32, remaining: 23 }, input_bytes: { used: 920000, limit: 8388608, remaining: 7468608 }, output_bytes: 40210, model_tokens: { input: 210000, output: 9100, total: null } },
    { id: "loop-test", number: 3, requests: { used: 32, limit: 32, remaining: 0 }, input_bytes: { used: 2050000, limit: 8388608, remaining: 6338608 }, output_bytes: 12000, model_tokens: { input: 90000, output: 2000, total: null } },
  ],
  recent_requests: [
    { time_unix_ms: now - 9000, method: "POST", path: "/v1/messages", status: 200, duration_ms: 1840.2, blocked: false, reason: null, task: "refactor-42" },
    { time_unix_ms: now - 7000, method: "POST", path: "/v1/responses", status: 200, duration_ms: 412.6, blocked: false, reason: null, task: "docs-pass" },
    { time_unix_ms: now - 5000, method: "POST", path: "/v1/chat/completions", status: 400, duration_ms: 0.21, blocked: true, reason: "task_requests_exceeded", task: "loop-test" },
    { time_unix_ms: now - 3000, method: "POST", path: "/v1/messages", status: 400, duration_ms: 0.18, blocked: true, reason: "duplicate_request", task: "refactor-42" },
    { time_unix_ms: now - 1000, method: "POST", path: "/v1/messages", status: 200, duration_ms: 2310.2, blocked: false, reason: null, task: "refactor-42" },
  ],
};

export const mockSetup = {
  configured: true,
  upstream: "https://api.anthropic.com",
  listen: "127.0.0.1:8787",
  model: "gpt-5.5",
  configDir: "~/.config/kestrel",
  settings: { max_request_bytes: 1048576, max_task_requests: 32, max_task_input_bytes: 8388608, duplicate_window_ms: 2000, max_identical_requests: 3, max_attempts: 1, retries: 0 },
};

export const runningMock = { clients: {claude:true, codex:true}, setup: mockSetup, running: true, status: mockStatus };
export const firstRunMock = { setup: { ...mockSetup, configured: false, upstream: "" }, running: false, status: null };
