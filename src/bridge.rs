//! Explicit Messages <-> Chat and Responses -> Messages adapters. Unknown semantics fail closed.
use crate::{usage::Chunk, *};
use serde_json::Value as V;
use std::io;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    MessagesToChat,
    ChatToMessages,
    ResponsesToMessages,
}

pub fn error(status: StatusCode) -> Response {
    let kind = match status.as_u16() {
        401 => "authentication_error",
        403 => "permission_error",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "api_error",
    };
    (status,Json(json!({"type":"error","error":{"type":kind,"message":format!("Messages bridge rejected request or upstream response ({status})")}}))).into_response()
}

pub fn chat_error(status: StatusCode) -> Response {
    let kind = match status.as_u16() {
        401 => "authentication_error",
        403 => "permission_error",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "server_error",
    };
    (status,Json(json!({"error":{"message":format!("Chat bridge rejected request or upstream response ({status})"),"type":kind,"code":kind}}))).into_response()
}

pub fn responses_error(status: StatusCode) -> Response {
    let kind = match status.as_u16() {
        401 => "authentication_error",
        403 => "permission_error",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "server_error",
    };
    (status,Json(json!({"error":{"message":format!("Responses bridge rejected request or upstream response ({status})"),"type":kind,"code":kind}}))).into_response()
}

pub fn responses_reject(reason: &'static str, detail: &'static str) -> Response {
    let mut response = (
        StatusCode::BAD_REQUEST,
        [("x-should-retry", "false")],
        Json(json!({
            "error": {
                "message": format!("Kestrel: Responses bridge rejected request: {detail}"),
                "type": "invalid_request_error",
                "code": reason,
            }
        })),
    )
        .into_response();
    response.extensions_mut().insert(status::Rejected(reason));
    response
}

pub fn mode_error(mode: Mode, status: StatusCode) -> Response {
    match mode {
        Mode::MessagesToChat => error(status),
        Mode::ChatToMessages => chat_error(status),
        Mode::ResponsesToMessages => responses_error(status),
    }
}
fn fields(v: &V, allowed: &str) -> Option<()> {
    v.as_object()?
        .keys()
        .all(|k| allowed.split_whitespace().any(|a| a == k))
        .then_some(())
}
pub fn request(bytes: &Bytes) -> Option<(Bytes, bool)> {
    let mut v: V = serde_json::from_slice(bytes).ok()?;
    fields(
        &v,
        "model messages system max_tokens temperature top_p stream tools stop_sequences",
    )?;
    v["model"].as_str()?;
    if v["max_tokens"].as_u64()? == 0 {
        return None;
    }
    let mut messages = vec![];
    let obj = v.as_object_mut()?;
    let stream = obj.get("stream").map_or(Some(false), V::as_bool)?;
    if stream {
        obj.insert("stream_options".into(), json!({"include_usage":true}));
    }
    if let Some(s) = obj.remove("system") {
        messages.push(json!({"role":"system","content":s.as_str()?}));
    }
    if let Some(s) = obj.remove("stop_sequences") {
        obj.insert("stop".into(), s);
    }
    if let Some(tools) = obj.get_mut("tools") {
        for t in tools.as_array_mut()? {
            fields(t, "name description input_schema")?;
            let mut f =
                json!({"name":t["name"].as_str()?,"parameters":t["input_schema"].as_object()?});
            if let Some(d) = t.get("description") {
                f["description"] = json!(d.as_str()?);
            }
            *t = json!({"type":"function","function":f});
        }
    }
    let input = obj.remove("messages")?;
    if input.as_array()?.is_empty() {
        return None;
    }
    for m in input.as_array()? {
        fields(m, "role content")?;
        let role = m["role"].as_str()?;
        if !matches!(role, "assistant" | "user") {
            return None;
        }
        if m["content"].is_string() {
            messages.push(m.clone());
            continue;
        }
        let mut text = vec![];
        let mut calls = vec![];
        let blocks = m["content"].as_array()?;
        if blocks.is_empty() {
            return None;
        }
        for b in blocks {
            match b["type"].as_str()? {
                "text" if calls.is_empty() => {
                    fields(b, "type text")?;
                    text.push(b["text"].as_str()?);
                }
                "tool_use" if role == "assistant" => {
                    fields(b, "type id name input")?;
                    b["input"].as_object()?;
                    calls.push(json!({"id":b["id"].as_str()?,"type":"function","function":{"name":b["name"].as_str()?,"arguments":b["input"].to_string()}}));
                }
                "tool_result" if role == "user" && text.is_empty() => {
                    fields(b, "type tool_use_id content")?;
                    messages.push(json!({"role":"tool","tool_call_id":b["tool_use_id"].as_str()?,"content":b["content"].as_str()?}));
                }
                _ => return None,
            }
        }
        if !text.is_empty() || !calls.is_empty() {
            let mut out = json!({"role":role,"content":text.concat()});
            if !calls.is_empty() {
                out["tool_calls"] = json!(calls);
            }
            messages.push(out);
        }
    }
    obj.insert("messages".into(), json!(messages));
    Some((v.to_string().into(), stream))
}
fn reason(v: &V, tools: bool) -> Option<&'static str> {
    match v.as_str()? {
        "stop" if !tools => Some("end_turn"),
        "length" => Some("max_tokens"),
        "tool_calls" if tools => Some("tool_use"),
        _ => None,
    }
}
fn usage(v: &V) -> Option<V> {
    Some(
        json!({"input_tokens":v["prompt_tokens"].as_u64()?,"output_tokens":v["completion_tokens"].as_u64()?}),
    )
}
fn arguments(s: &str) -> Option<V> {
    let v: V = serde_json::from_str(s).ok()?;
    v.is_object().then_some(v)
}
fn answer(v: V) -> Option<V> {
    if v.get("error").is_some() || v["choices"].as_array()?.len() != 1 {
        return None;
    }
    let c = &v["choices"][0];
    let m = &c["message"];
    let mut blocks = vec![];
    if let Some(s) = m["content"].as_str() {
        blocks.push(json!({"type":"text","text":s}));
    }
    let mut tools = false;
    if let Some(calls) = m["tool_calls"].as_array() {
        for t in calls {
            tools = true;
            blocks.push(json!({"type":"tool_use","id":t["id"].as_str()?,"name":t["function"]["name"].as_str()?,"input":arguments(t["function"]["arguments"].as_str()?)?}));
        }
    }
    if blocks.is_empty() {
        return None;
    }
    let mut msg = json!({"id":v["id"].as_str()?,"model":v["model"].as_str()?,"role":"assistant","type":"message","content":blocks,"stop_reason":reason(&c["finish_reason"],tools)?,"stop_sequence":null});
    if !v["usage"].is_null() {
        msg["usage"] = usage(&v["usage"])?;
    }
    Some(msg)
}
pub async fn json_body(mut r: reqwest::Response) -> Option<Bytes> {
    let mut bytes = vec![];
    while let Some(b) = r.chunk().await.ok()? {
        if bytes.len() + b.len() > 4 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&b);
    }
    Some(
        answer(serde_json::from_slice(&bytes).ok()?)?
            .to_string()
            .into(),
    )
}

#[derive(Default)]
struct Tool {
    id: String,
    name: String,
    args: String,
    // Chat may interleave tools. Messages requires sequential content blocks.
    boundaries: Vec<usize>,
}
impl Tool {
    fn start(&self, out: &mut String, index: usize) {
        emit(
            out,
            json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":self.id,"name":self.name,"input":{}}}),
        );
    }
    fn delta(out: &mut String, index: usize, fragment: &str) {
        emit(
            out,
            json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":fragment}}),
        );
    }
}

#[derive(Default)]
struct Events {
    started: bool,
    text: bool,
    tools: std::collections::BTreeMap<usize, Tool>,
    tool_bytes: usize,
    fragments: usize,
    stop: Option<&'static str>,
    counts: Option<V>,
    done: bool,
}
fn emit(out: &mut String, v: V) {
    out.push_str(&format!(
        "event: {}\ndata: {v}\n\n",
        v["type"].as_str().unwrap_or_default()
    ));
}
impl Events {
    fn push(&mut self, raw: &[u8]) -> Option<String> {
        let s = std::str::from_utf8(raw)
            .ok()?
            .trim_start_matches('\u{feff}');
        let data = s
            .split(['\r', '\n'])
            .filter_map(|l| l.strip_prefix("data:"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = String::new();
        if data.is_empty() {
            return Some(out);
        }
        if data.trim() == "[DONE]" {
            let mut d = json!({"type":"message_delta","delta":{"stop_reason":self.stop?,"stop_sequence":null}});
            if let Some(u) = self.counts.take() {
                d["usage"] = u;
            }
            emit(&mut out, d);
            emit(&mut out, json!({"type":"message_stop"}));
            self.done = true;
            return Some(out);
        }
        let v: V = serde_json::from_str(&data).ok()?;
        if v.get("error").is_some() {
            return None;
        }
        if !v["usage"].is_null() {
            self.counts = Some(usage(&v["usage"])?);
        }
        let choices = v["choices"].as_array()?;
        if choices.is_empty() {
            return Some(out);
        }
        if choices.len() != 1 || self.stop.is_some() {
            return None;
        }
        if !self.started {
            emit(
                &mut out,
                json!({"type":"message_start","message":{"id":v["id"].as_str()?,"model":v["model"].as_str()?,"type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null}}),
            );
            self.started = true;
        }
        let c = &choices[0];
        let d = &c["delta"];
        if let Some(t) = d["content"].as_str().filter(|s| !s.is_empty()) {
            if !self.tools.is_empty() {
                return None;
            }
            if !self.text {
                emit(
                    &mut out,
                    json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                );
                self.text = true;
            }
            emit(
                &mut out,
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":t}}),
            );
        }
        if !d["tool_calls"].is_null() {
            for call in d["tool_calls"].as_array()? {
                let index = usize::try_from(call["index"].as_u64()?).ok()?;
                if index >= 128 {
                    return None;
                }
                let f = &call["function"];
                if self.tools.is_empty() && self.text {
                    emit(&mut out, json!({"type":"content_block_stop","index":0}));
                }
                let tool = self.tools.entry(index).or_default();
                // Some providers split both metadata fields across independent
                // deltas. A nonempty argument fragment closes that tool's header.
                for (value, dest) in [(&call["id"], &mut tool.id), (&f["name"], &mut tool.name)] {
                    if value.is_null() {
                        continue;
                    }
                    let part = value.as_str()?;
                    if !part.is_empty() && !tool.args.is_empty() {
                        return None;
                    }
                    self.tool_bytes += part.len();
                    if self.tool_bytes > 1048576 {
                        return None;
                    }
                    dest.push_str(part);
                }
                if !f["arguments"].is_null() {
                    let part = f["arguments"].as_str()?;
                    if part.is_empty() {
                        continue;
                    }
                    if tool.id.is_empty() || tool.name.is_empty() {
                        return None;
                    }
                    if index == 0 && tool.args.is_empty() {
                        tool.start(&mut out, usize::from(self.text));
                    }
                    self.tool_bytes += part.len();
                    self.fragments += 1;
                    if self.tool_bytes > 1048576 || self.fragments > 16384 {
                        return None;
                    }
                    tool.args.push_str(part);
                    if index == 0 {
                        Tool::delta(&mut out, usize::from(self.text), part);
                    } else {
                        tool.boundaries.push(tool.args.len());
                    }
                }
            }
        }
        if !c["finish_reason"].is_null() {
            let tools = !self.tools.is_empty();
            if !tools && !self.text {
                return None;
            }
            self.stop = Some(reason(&c["finish_reason"], tools)?);
            if !tools {
                emit(&mut out, json!({"type":"content_block_stop","index":0}));
            }
            let mut ids = std::collections::HashSet::new();
            for i in 0..self.tools.len() {
                let tool = self.tools.get(&i)?;
                if !ids.insert(&tool.id) {
                    return None;
                }
                arguments(&tool.args)?;
                let index = i + usize::from(self.text);
                if i != 0 {
                    tool.start(&mut out, index);
                    let mut start = 0;
                    for &end in &tool.boundaries {
                        Tool::delta(&mut out, index, &tool.args[start..end]);
                        start = end;
                    }
                }
                emit(&mut out, json!({"type":"content_block_stop","index":index}));
            }
        }
        Some(out)
    }
}
pub fn stream(
    input: impl Stream<Item = io::Result<Chunk>> + Send,
) -> impl Stream<Item = io::Result<Chunk>> + Send {
    async_stream::stream! {
        pin_mut!(input);
        let mut state = Events::default();
        while let Some(Ok(mut chunk)) = input.next().await {
            let Some(out) = state.push(&chunk.bytes) else { break };
            chunk.bytes = out.into();
            yield Ok(chunk);
            if state.done { return }
        }
        yield Ok(Chunk::from(Bytes::from_static(b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"Invalid or interrupted upstream stream\"}}\n\n")));
        yield Err(io::Error::other("incomplete chat stream"));
    }
}

fn extract_text_content(v: &V) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_owned());
    }
    let blocks = v.as_array()?;
    if blocks.is_empty() {
        return None;
    }
    let mut out = String::new();
    for b in blocks {
        fields(b, "type text")?;
        if b["type"].as_str()? != "text" {
            return None;
        }
        out.push_str(b["text"].as_str()?);
    }
    Some(out)
}

fn push_anthropic_blocks(messages: &mut Vec<V>, role: &str, mut blocks: Vec<V>) {
    if let Some(last) = messages.last_mut()
        && last["role"].as_str() == Some(role)
        && let Some(arr) = last["content"].as_array_mut()
    {
        arr.append(&mut blocks);
        return;
    }
    messages.push(json!({"role": role, "content": blocks}));
}

/// Translates an OpenAI Chat Completions request to an Anthropic Messages request.
/// Returns `(translated_bytes, streaming, include_usage)`.
pub fn chat_request(bytes: &Bytes) -> Option<(Bytes, bool, bool)> {
    let v: V = serde_json::from_slice(bytes).ok()?;
    fields(
        &v,
        "model messages max_tokens max_completion_tokens temperature top_p stream stream_options stop tools tool_choice parallel_tool_calls n",
    )?;
    let model = v["model"].as_str()?;
    if model.is_empty() {
        return None;
    }
    if let Some(n) = v.get("n").filter(|n| !n.is_null())
        && n.as_u64()? != 1
    {
        return None;
    }
    let max_t = match v.get("max_tokens").filter(|x| !x.is_null()) {
        Some(x) => Some(x.as_u64()?),
        None => None,
    };
    let max_ct = match v.get("max_completion_tokens").filter(|x| !x.is_null()) {
        Some(x) => Some(x.as_u64()?),
        None => None,
    };
    let max_tokens = match (max_t, max_ct) {
        (Some(a), Some(b)) if a == b && a > 0 => a,
        (Some(_), Some(_)) => return None,
        (Some(a), None) | (None, Some(a)) if a > 0 => a,
        (Some(_), None) | (None, Some(_)) => return None,
        (None, None) => 4096,
    };
    let stream = match v.get("stream").filter(|x| !x.is_null()) {
        Some(x) => x.as_bool()?,
        None => false,
    };
    let mut include_usage = true;
    if let Some(so) = v.get("stream_options").filter(|x| !x.is_null()) {
        if !stream {
            return None;
        }
        fields(so, "include_usage")?;
        if let Some(iu) = so.get("include_usage").filter(|x| !x.is_null()) {
            include_usage = iu.as_bool()?;
        }
    }

    let mut out = serde_json::Map::new();
    out.insert("model".into(), json!(model));
    out.insert("max_tokens".into(), json!(max_tokens));
    if stream {
        out.insert("stream".into(), json!(true));
    }
    for key in ["temperature", "top_p"] {
        if let Some(val) = v.get(key).filter(|x| !x.is_null()) {
            val.as_f64()?;
            out.insert(key.into(), val.clone());
        }
    }
    if let Some(stop) = v.get("stop").filter(|x| !x.is_null()) {
        let seqs = if let Some(s) = stop.as_str() {
            vec![json!(s)]
        } else {
            let arr = stop.as_array()?;
            let mut seqs = Vec::with_capacity(arr.len());
            for item in arr {
                seqs.push(json!(item.as_str()?));
            }
            seqs
        };
        if !seqs.is_empty() {
            out.insert("stop_sequences".into(), V::Array(seqs));
        }
    }
    if let Some(tools) = v.get("tools").filter(|x| !x.is_null()) {
        let mut mapped = Vec::new();
        for t in tools.as_array()? {
            fields(t, "type function")?;
            if t["type"].as_str()? != "function" {
                return None;
            }
            let f = &t["function"];
            fields(f, "name description parameters strict")?;
            if let Some(strict) = f.get("strict").filter(|x| !x.is_null())
                && strict.as_bool()?
            {
                return None;
            }
            let name = f["name"].as_str()?;
            if name.is_empty() {
                return None;
            }
            let schema = match f.get("parameters").filter(|x| !x.is_null()) {
                Some(p) => {
                    p.as_object()?;
                    p.clone()
                }
                None => json!({"type":"object","properties":{}}),
            };
            let mut tool = json!({"name": name, "input_schema": schema});
            if let Some(d) = f.get("description").filter(|x| !x.is_null()) {
                tool["description"] = json!(d.as_str()?);
            }
            mapped.push(tool);
        }
        if !mapped.is_empty() {
            out.insert("tools".into(), V::Array(mapped));
        }
    }
    let mut tool_choice = match v.get("tool_choice").filter(|x| !x.is_null()) {
        Some(tc) => {
            let mapped = if let Some(s) = tc.as_str() {
                match s {
                    "auto" => json!({"type":"auto"}),
                    "required" => json!({"type":"any"}),
                    "none" => json!({"type":"none"}),
                    _ => return None,
                }
            } else {
                fields(tc, "type function")?;
                if tc["type"].as_str()? != "function" {
                    return None;
                }
                let f = &tc["function"];
                fields(f, "name")?;
                let name = f["name"].as_str()?;
                if name.is_empty() {
                    return None;
                }
                json!({"type":"tool","name":name})
            };
            Some(mapped)
        }
        None => None,
    };
    if let Some(ptc) = v.get("parallel_tool_calls").filter(|x| !x.is_null()) {
        let parallel = ptc.as_bool()?;
        if !parallel {
            let tc = tool_choice.get_or_insert_with(|| json!({"type":"auto"}));
            if tc["type"].as_str() == Some("none") {
                return None;
            }
            tc["disable_parallel_tool_use"] = json!(true);
        }
    }
    if let Some(tc) = tool_choice {
        out.insert("tool_choice".into(), tc);
    }

    let input = v["messages"].as_array()?;
    if input.is_empty() {
        return None;
    }
    let mut system_parts = Vec::new();
    let mut messages = Vec::new();
    for m in input {
        let role = m["role"].as_str()?;
        match role {
            "system" | "developer" => {
                if !messages.is_empty() {
                    return None;
                }
                fields(m, "role content")?;
                let text = extract_text_content(&m["content"])?;
                if !text.is_empty() {
                    system_parts.push(text);
                }
            }
            "user" => {
                fields(m, "role content")?;
                let text = extract_text_content(&m["content"])?;
                push_anthropic_blocks(
                    &mut messages,
                    "user",
                    vec![json!({"type":"text","text":text})],
                );
            }
            "assistant" => {
                fields(m, "role content tool_calls")?;
                let mut blocks = Vec::new();
                if let Some(c) = m.get("content").filter(|x| !x.is_null()) {
                    let text = extract_text_content(c)?;
                    if !text.is_empty() {
                        blocks.push(json!({"type":"text","text":text}));
                    }
                }
                if let Some(calls) = m.get("tool_calls").filter(|x| !x.is_null()) {
                    for call in calls.as_array()? {
                        fields(call, "id type function")?;
                        if call["type"].as_str()? != "function" {
                            return None;
                        }
                        let id = call["id"].as_str()?;
                        if id.is_empty() {
                            return None;
                        }
                        let f = &call["function"];
                        fields(f, "name arguments")?;
                        let name = f["name"].as_str()?;
                        if name.is_empty() {
                            return None;
                        }
                        let parsed = arguments(f["arguments"].as_str()?)?;
                        blocks.push(json!({"type":"tool_use","id":id,"name":name,"input":parsed}));
                    }
                }
                if blocks.is_empty() {
                    return None;
                }
                push_anthropic_blocks(&mut messages, "assistant", blocks);
            }
            "tool" => {
                fields(m, "role tool_call_id content")?;
                let id = m["tool_call_id"].as_str()?;
                if id.is_empty() {
                    return None;
                }
                let text = extract_text_content(&m["content"])?;
                push_anthropic_blocks(
                    &mut messages,
                    "user",
                    vec![json!({"type":"tool_result","tool_use_id":id,"content":text})],
                );
            }
            _ => return None,
        }
    }
    if messages.is_empty() {
        return None;
    }
    if !system_parts.is_empty() {
        out.insert("system".into(), json!(system_parts.join("\n\n")));
    }
    out.insert("messages".into(), V::Array(messages));
    Some((V::Object(out).to_string().into(), stream, include_usage))
}

fn chat_finish_reason(v: &V, tools: bool) -> Option<&'static str> {
    match v.as_str()? {
        "end_turn" | "stop_sequence" if !tools => Some("stop"),
        "max_tokens" => Some("length"),
        "tool_use" if tools => Some("tool_calls"),
        "refusal" if !tools => Some("content_filter"),
        _ => None,
    }
}

fn chat_usage_json(input: u64, output: u64) -> V {
    json!({
        "prompt_tokens": input,
        "completion_tokens": output,
        "total_tokens": input.saturating_add(output),
    })
}

fn chat_answer(v: V) -> Option<V> {
    if v.get("error").is_some()
        || v["type"].as_str() != Some("message")
        || v["role"].as_str() != Some("assistant")
    {
        return None;
    }
    let id = v["id"].as_str()?;
    let model = v["model"].as_str()?;
    let blocks = v["content"].as_array()?;
    if blocks.is_empty() {
        return None;
    }
    let mut text = String::new();
    let mut has_text = false;
    let mut tool_calls = Vec::new();
    let mut tool_ids = std::collections::HashSet::new();
    for b in blocks {
        match b["type"].as_str()? {
            "text" => {
                text.push_str(b["text"].as_str()?);
                has_text = true;
            }
            "tool_use" => {
                let tid = b["id"].as_str()?;
                let name = b["name"].as_str()?;
                if tid.is_empty() || name.is_empty() || !tool_ids.insert(tid) {
                    return None;
                }
                b["input"].as_object()?;
                tool_calls.push(json!({
                    "id": tid,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": b["input"].to_string(),
                    }
                }));
            }
            _ => return None,
        }
    }
    let has_tools = !tool_calls.is_empty();
    let finish_reason = chat_finish_reason(&v["stop_reason"], has_tools)?;
    let mut msg = json!({
        "role": "assistant",
        "content": if has_text { json!(text) } else { V::Null },
    });
    if has_tools {
        msg["tool_calls"] = V::Array(tool_calls);
    }
    let mut out = json!({
        "id": id,
        "object": "chat.completion",
        "created": 0,
        "model": model,
        "choices": [{
            "index": 0,
            "message": msg,
            "finish_reason": finish_reason,
        }],
    });
    if let Some(u) = v.get("usage").filter(|x| !x.is_null()) {
        let input = u["input_tokens"].as_u64()?;
        let output = u["output_tokens"].as_u64()?;
        out["usage"] = chat_usage_json(input, output);
    }
    Some(out)
}

pub async fn chat_json_body(mut r: reqwest::Response) -> Option<Bytes> {
    let mut bytes = vec![];
    while let Some(b) = r.chunk().await.ok()? {
        if bytes.len() + b.len() > 4 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&b);
    }
    Some(
        chat_answer(serde_json::from_slice(&bytes).ok()?)?
            .to_string()
            .into(),
    )
}

enum ActiveBlock {
    Text {
        block_index: usize,
    },
    Tool {
        block_index: usize,
        tool_index: usize,
        args: String,
        initial_input: V,
        saw_delta: bool,
    },
}

struct ChatEvents {
    started: bool,
    id: String,
    model: String,
    next_block: usize,
    active: Option<ActiveBlock>,
    has_text: bool,
    tool_count: usize,
    tool_ids: std::collections::HashSet<String>,
    tool_bytes: usize,
    fragments: usize,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    stop: Option<&'static str>,
    include_usage: bool,
    done: bool,
}

impl ChatEvents {
    fn new(include_usage: bool) -> Self {
        Self {
            started: false,
            id: String::new(),
            model: String::new(),
            next_block: 0,
            active: None,
            has_text: false,
            tool_count: 0,
            tool_ids: std::collections::HashSet::new(),
            tool_bytes: 0,
            fragments: 0,
            input_tokens: None,
            output_tokens: None,
            stop: None,
            include_usage,
            done: false,
        }
    }

    fn emit_chunk(&self, out: &mut String, delta: V, finish_reason: Option<&str>) {
        let v = json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": 0,
            "model": self.model,
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish_reason,
            }]
        });
        out.push_str(&format!("data: {v}\n\n"));
    }

    fn push(&mut self, raw: &[u8]) -> Option<String> {
        let s = std::str::from_utf8(raw)
            .ok()?
            .trim_start_matches('\u{feff}');
        let data = s
            .split(['\r', '\n'])
            .filter_map(|l| {
                l.strip_prefix("data:")
                    .map(|v| v.strip_prefix(' ').unwrap_or(v))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = String::new();
        if data.is_empty() {
            return Some(out);
        }
        let v: V = serde_json::from_str(&data).ok()?;
        let kind = v["type"].as_str()?;
        match kind {
            "ping" => Some(out),
            "error" => None,
            "message_start" => {
                if self.started {
                    return None;
                }
                let msg = &v["message"];
                if msg["type"].as_str() != Some("message")
                    || msg["role"].as_str() != Some("assistant")
                {
                    return None;
                }
                self.id = msg["id"].as_str()?.to_owned();
                self.model = msg["model"].as_str()?.to_owned();
                if let Some(u) = msg.get("usage").filter(|x| !x.is_null()) {
                    if let Some(i) = u["input_tokens"].as_u64() {
                        self.input_tokens = Some(i);
                    }
                    if let Some(o) = u["output_tokens"].as_u64() {
                        self.output_tokens = Some(o);
                    }
                }
                self.started = true;
                self.emit_chunk(&mut out, json!({"role": "assistant", "content": ""}), None);
                Some(out)
            }
            "content_block_start" => {
                if !self.started || self.stop.is_some() || self.active.is_some() {
                    return None;
                }
                let idx = usize::try_from(v["index"].as_u64()?).ok()?;
                if idx != self.next_block {
                    return None;
                }
                self.next_block += 1;
                let cb = &v["content_block"];
                match cb["type"].as_str()? {
                    "text" => {
                        let initial = cb["text"].as_str()?;
                        self.has_text = true;
                        if !initial.is_empty() {
                            self.emit_chunk(&mut out, json!({"content": initial}), None);
                        }
                        self.active = Some(ActiveBlock::Text { block_index: idx });
                        Some(out)
                    }
                    "tool_use" => {
                        if self.tool_count >= 128 {
                            return None;
                        }
                        let tid = cb["id"].as_str()?;
                        let name = cb["name"].as_str()?;
                        if tid.is_empty()
                            || name.is_empty()
                            || !self.tool_ids.insert(tid.to_owned())
                        {
                            return None;
                        }
                        let input = cb.get("input").cloned().unwrap_or_else(|| json!({}));
                        input.as_object()?;
                        self.tool_bytes += tid.len() + name.len();
                        if self.tool_bytes > 1_048_576 {
                            return None;
                        }
                        let tool_index = self.tool_count;
                        self.tool_count += 1;
                        self.emit_chunk(
                            &mut out,
                            json!({
                                "tool_calls": [{
                                    "index": tool_index,
                                    "id": tid,
                                    "type": "function",
                                    "function": {
                                        "name": name,
                                        "arguments": ""
                                    }
                                }]
                            }),
                            None,
                        );
                        self.active = Some(ActiveBlock::Tool {
                            block_index: idx,
                            tool_index,
                            args: String::new(),
                            initial_input: input,
                            saw_delta: false,
                        });
                        Some(out)
                    }
                    _ => None,
                }
            }
            "content_block_delta" => {
                if !self.started || self.stop.is_some() {
                    return None;
                }
                let idx = usize::try_from(v["index"].as_u64()?).ok()?;
                let delta = &v["delta"];
                let active = self.active.as_mut()?;
                match (active, delta["type"].as_str()?) {
                    (ActiveBlock::Text { block_index }, "text_delta") if *block_index == idx => {
                        let text = delta["text"].as_str()?;
                        if !text.is_empty() {
                            self.emit_chunk(&mut out, json!({"content": text}), None);
                        }
                        Some(out)
                    }
                    (
                        ActiveBlock::Tool {
                            block_index,
                            tool_index,
                            args,
                            initial_input,
                            saw_delta,
                        },
                        "input_json_delta",
                    ) if *block_index == idx => {
                        let part = delta["partial_json"].as_str()?;
                        if !part.is_empty() {
                            if !initial_input.as_object().is_some_and(|m| m.is_empty()) {
                                return None;
                            }
                            self.tool_bytes += part.len();
                            self.fragments += 1;
                            if self.tool_bytes > 1_048_576 || self.fragments > 16384 {
                                return None;
                            }
                            *saw_delta = true;
                            args.push_str(part);
                            let ti = *tool_index;
                            self.emit_chunk(
                                &mut out,
                                json!({
                                    "tool_calls": [{
                                        "index": ti,
                                        "function": {
                                            "arguments": part
                                        }
                                    }]
                                }),
                                None,
                            );
                        }
                        Some(out)
                    }
                    _ => None,
                }
            }
            "content_block_stop" => {
                if !self.started || self.stop.is_some() {
                    return None;
                }
                let idx = usize::try_from(v["index"].as_u64()?).ok()?;
                let active = self.active.take()?;
                match active {
                    ActiveBlock::Text { block_index } if block_index == idx => Some(out),
                    ActiveBlock::Tool {
                        block_index,
                        tool_index,
                        args,
                        initial_input,
                        saw_delta,
                    } if block_index == idx => {
                        let final_args = if saw_delta {
                            args
                        } else {
                            let serialized = initial_input.to_string();
                            self.emit_chunk(
                                &mut out,
                                json!({
                                    "tool_calls": [{
                                        "index": tool_index,
                                        "function": {
                                            "arguments": serialized
                                        }
                                    }]
                                }),
                                None,
                            );
                            serialized
                        };
                        arguments(&final_args)?;
                        Some(out)
                    }
                    _ => None,
                }
            }
            "message_delta" => {
                if !self.started || self.stop.is_some() || self.active.is_some() {
                    return None;
                }
                let has_tools = self.tool_count > 0;
                if !has_tools && !self.has_text {
                    return None;
                }
                if let Some(u) = v.get("usage").filter(|x| !x.is_null()) {
                    if let Some(i) = u["input_tokens"].as_u64() {
                        self.input_tokens = Some(i);
                    }
                    if let Some(o) = u["output_tokens"].as_u64() {
                        self.output_tokens = Some(o);
                    }
                }
                let finish = chat_finish_reason(&v["delta"]["stop_reason"], has_tools)?;
                self.stop = Some(finish);
                self.emit_chunk(&mut out, json!({}), Some(finish));
                Some(out)
            }
            "message_stop" => {
                if !self.started || self.stop.is_none() || self.active.is_some() {
                    return None;
                }
                if self.include_usage
                    && let (Some(input), Some(output)) = (self.input_tokens, self.output_tokens)
                {
                    let u = json!({
                        "id": self.id,
                        "object": "chat.completion.chunk",
                        "created": 0,
                        "model": self.model,
                        "choices": [],
                        "usage": chat_usage_json(input, output),
                    });
                    out.push_str(&format!("data: {u}\n\n"));
                }
                out.push_str("data: [DONE]\n\n");
                self.done = true;
                Some(out)
            }
            _ => None,
        }
    }
}

pub fn chat_stream(
    input: impl Stream<Item = io::Result<Chunk>> + Send,
    include_usage: bool,
) -> impl Stream<Item = io::Result<Chunk>> + Send {
    async_stream::stream! {
        pin_mut!(input);
        let mut state = ChatEvents::new(include_usage);
        while let Some(Ok(mut chunk)) = input.next().await {
            let Some(out) = state.push(&chunk.bytes) else { break };
            chunk.bytes = out.into();
            yield Ok(chunk);
            if state.done { return }
        }
        yield Ok(Chunk::from(Bytes::from_static(b"data: {\"error\":{\"message\":\"Invalid or interrupted upstream stream\",\"type\":\"server_error\",\"code\":\"upstream_stream_error\"}}\n\n")));
        yield Err(io::Error::other("incomplete messages stream"));
    }
}

type ResponsesReject = (&'static str, &'static str);

fn extract_responses_input_text(v: &V, allow_output_text: bool) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_owned());
    }
    let blocks = v.as_array()?;
    if blocks.is_empty() {
        return None;
    }
    let mut out = String::new();
    for b in blocks {
        let kind = b["type"].as_str()?;
        match kind {
            "input_text" | "text" if !allow_output_text => {
                fields(b, "type text")?;
                out.push_str(b["text"].as_str()?);
            }
            "output_text" if allow_output_text => {
                fields(b, "type text annotations logprobs")?;
                if let Some(ann) = b.get("annotations").filter(|x| !x.is_null())
                    && !ann.as_array()?.is_empty()
                {
                    return None;
                }
                if let Some(lp) = b.get("logprobs").filter(|x| !x.is_null())
                    && !lp.as_array()?.is_empty()
                {
                    return None;
                }
                out.push_str(b["text"].as_str()?);
            }
            "text" if allow_output_text => {
                fields(b, "type text")?;
                out.push_str(b["text"].as_str()?);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn check_optional_item_meta(item: &V) -> Option<()> {
    if let Some(id) = item.get("id").filter(|x| !x.is_null()) {
        id.as_str()?;
    }
    if let Some(status) = item.get("status").filter(|x| !x.is_null())
        && status.as_str()? != "completed"
    {
        return None;
    }
    Some(())
}

/// Translates a stateless OpenAI Responses API request to an Anthropic Messages request.
/// Rejects stateful fields (`previous_response_id`, `conversation`, `store=true`,
/// `background=true`, `item_reference`), built-in/server tools, reasoning/media items,
/// and any field that cannot be equivalently represented on Anthropic Messages.
pub fn responses_request(bytes: &Bytes) -> Result<(Bytes, bool), ResponsesReject> {
    let invalid = || {
        (
            "invalid_responses_request",
            "request is malformed or missing required fields",
        )
    };
    let v: V = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let obj = v.as_object().ok_or_else(invalid)?;

    if obj
        .get("previous_response_id")
        .is_some_and(|val| !val.is_null())
    {
        return Err((
            "unsupported_stateful_responses",
            "stateful field previous_response_id cannot be translated to Anthropic Messages",
        ));
    }
    if obj.get("conversation").is_some_and(|val| !val.is_null()) {
        return Err((
            "unsupported_stateful_responses",
            "stateful field conversation cannot be translated to Anthropic Messages",
        ));
    }
    if let Some(store) = obj.get("store").filter(|x| !x.is_null()) {
        match store.as_bool() {
            Some(true) => {
                return Err((
                    "unsupported_stateful_responses",
                    "store=true is stateful and cannot be translated to Anthropic Messages",
                ));
            }
            Some(false) => {}
            None => return Err(invalid()),
        }
    }
    if let Some(bg) = obj.get("background").filter(|x| !x.is_null()) {
        match bg.as_bool() {
            Some(true) => {
                return Err((
                    "unsupported_stateful_responses",
                    "background=true is stateful and cannot be translated to Anthropic Messages",
                ));
            }
            Some(false) => {}
            None => return Err(invalid()),
        }
    }

    const ALLOWED: &str = "model input instructions max_output_tokens temperature top_p stream tools tool_choice parallel_tool_calls store background text previous_response_id conversation";
    if fields(&v, ALLOWED).is_none() {
        return Err((
            "unsupported_responses_field",
            "request contains fields that cannot be equivalently translated to Anthropic Messages",
        ));
    }

    let model = obj
        .get("model")
        .and_then(V::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    let max_tokens = match obj.get("max_output_tokens").filter(|x| !x.is_null()) {
        Some(x) => match x.as_u64() {
            Some(n) if n > 0 => n,
            _ => return Err(invalid()),
        },
        None => 4096,
    };
    let stream = match obj.get("stream").filter(|x| !x.is_null()) {
        Some(x) => x.as_bool().ok_or_else(invalid)?,
        None => false,
    };

    if let Some(text_cfg) = obj.get("text").filter(|x| !x.is_null()) {
        if fields(text_cfg, "format").is_none() {
            return Err((
                "unsupported_responses_field",
                "text options other than plain text format cannot be translated to Anthropic Messages",
            ));
        }
        if let Some(fmt) = text_cfg.get("format").filter(|x| !x.is_null())
            && (fields(fmt, "type").is_none() || fmt["type"].as_str() != Some("text"))
        {
            return Err((
                "unsupported_responses_field",
                "structured text.format cannot be equivalently translated to Anthropic Messages",
            ));
        }
    }

    let mut out = serde_json::Map::new();
    out.insert("model".into(), json!(model));
    out.insert("max_tokens".into(), json!(max_tokens));
    if stream {
        out.insert("stream".into(), json!(true));
    }
    for key in ["temperature", "top_p"] {
        if let Some(val) = obj.get(key).filter(|x| !x.is_null()) {
            val.as_f64().ok_or_else(invalid)?;
            out.insert(key.into(), val.clone());
        }
    }

    if let Some(tools) = obj.get("tools").filter(|x| !x.is_null()) {
        let arr = tools.as_array().ok_or_else(invalid)?;
        let mut mapped = Vec::with_capacity(arr.len());
        for t in arr {
            if t.get("type").and_then(V::as_str) != Some("function") {
                return Err((
                    "unsupported_responses_tool",
                    "only stateless function tools can be translated to Anthropic Messages",
                ));
            }
            if fields(t, "type name description parameters strict").is_none() {
                return Err((
                    "unsupported_responses_tool",
                    "function tool contains unsupported fields",
                ));
            }
            if let Some(strict) = t.get("strict").filter(|x| !x.is_null()) {
                match strict.as_bool() {
                    Some(true) => {
                        return Err((
                            "unsupported_responses_field",
                            "strict=true function schemas cannot be equivalently enforced on Anthropic Messages",
                        ));
                    }
                    Some(false) => {}
                    None => return Err(invalid()),
                }
            }
            let name = t
                .get("name")
                .and_then(V::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(invalid)?;
            let schema = match t.get("parameters").filter(|x| !x.is_null()) {
                Some(p) => {
                    p.as_object().ok_or_else(invalid)?;
                    p.clone()
                }
                None => json!({"type": "object", "properties": {}}),
            };
            let mut tool = json!({"name": name, "input_schema": schema});
            if let Some(d) = t.get("description").filter(|x| !x.is_null()) {
                let desc = d.as_str().ok_or_else(invalid)?;
                tool["description"] = json!(desc);
            }
            mapped.push(tool);
        }
        if !mapped.is_empty() {
            out.insert("tools".into(), V::Array(mapped));
        }
    }

    let mut tool_choice = match obj.get("tool_choice").filter(|x| !x.is_null()) {
        Some(tc) => {
            let mapped = if let Some(s) = tc.as_str() {
                match s {
                    "auto" => json!({"type": "auto"}),
                    "required" => json!({"type": "any"}),
                    "none" => json!({"type": "none"}),
                    _ => {
                        return Err(("unsupported_responses_tool", "unsupported tool_choice mode"));
                    }
                }
            } else {
                if fields(tc, "type name").is_none() || tc["type"].as_str() != Some("function") {
                    return Err((
                        "unsupported_responses_tool",
                        "only function tool_choice can be translated to Anthropic Messages",
                    ));
                }
                let name = tc
                    .get("name")
                    .and_then(V::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid)?;
                json!({"type": "tool", "name": name})
            };
            Some(mapped)
        }
        None => None,
    };
    if let Some(ptc) = obj.get("parallel_tool_calls").filter(|x| !x.is_null()) {
        let parallel = ptc.as_bool().ok_or_else(invalid)?;
        if !parallel {
            let tc = tool_choice.get_or_insert_with(|| json!({"type": "auto"}));
            if tc["type"].as_str() == Some("none") {
                return Err(invalid());
            }
            tc["disable_parallel_tool_use"] = json!(true);
        }
    }
    if let Some(tc) = tool_choice {
        out.insert("tool_choice".into(), tc);
    }

    let mut system_parts = Vec::new();
    if let Some(inst) = obj.get("instructions").filter(|x| !x.is_null()) {
        let text = inst.as_str().ok_or_else(invalid)?;
        if !text.is_empty() {
            system_parts.push(text.to_owned());
        }
    }

    let mut messages = Vec::new();
    let input = obj.get("input").ok_or_else(invalid)?;
    if let Some(s) = input.as_str() {
        if s.is_empty() {
            return Err(invalid());
        }
        messages.push(json!({"role": "user", "content": [{"type": "text", "text": s}]}));
    } else if let Some(items) = input.as_array() {
        if items.is_empty() {
            return Err(invalid());
        }
        let mut seen_call_ids = std::collections::HashSet::new();
        for item in items {
            let item_obj = item.as_object().ok_or_else(invalid)?;
            let item_type = match item_obj.get("type") {
                None => None,
                Some(t) => Some(t.as_str().ok_or_else(invalid)?),
            };
            match item_type {
                None | Some("message") => {
                    fields(item, "type role content id status").ok_or((
                        "unsupported_responses_item",
                        "message item contains unsupported fields",
                    ))?;
                    check_optional_item_meta(item).ok_or_else(invalid)?;
                    let role = item_obj
                        .get("role")
                        .and_then(V::as_str)
                        .ok_or_else(invalid)?;
                    let content = item_obj.get("content").ok_or_else(invalid)?;
                    match role {
                        "system" | "developer" => {
                            if !messages.is_empty() {
                                return Err((
                                    "unsupported_responses_item",
                                    "mid-conversation system or developer messages cannot be translated without reordering",
                                ));
                            }
                            let text = extract_responses_input_text(content, false).ok_or((
                                "unsupported_responses_item",
                                "only text content blocks can be translated to Anthropic Messages",
                            ))?;
                            if !text.is_empty() {
                                system_parts.push(text);
                            }
                        }
                        "user" => {
                            let text = extract_responses_input_text(content, false).ok_or((
                                "unsupported_responses_item",
                                "only text content blocks can be translated to Anthropic Messages",
                            ))?;
                            push_anthropic_blocks(
                                &mut messages,
                                "user",
                                vec![json!({"type": "text", "text": text})],
                            );
                        }
                        "assistant" => {
                            let text = extract_responses_input_text(content, true).ok_or((
                                "unsupported_responses_item",
                                "only plain assistant text blocks can be translated to Anthropic Messages",
                            ))?;
                            if text.is_empty() {
                                return Err(invalid());
                            }
                            push_anthropic_blocks(
                                &mut messages,
                                "assistant",
                                vec![json!({"type": "text", "text": text})],
                            );
                        }
                        _ => {
                            return Err((
                                "unsupported_responses_item",
                                "unsupported message role in input",
                            ));
                        }
                    }
                }
                Some("function_call") => {
                    fields(item, "type call_id name arguments id status").ok_or((
                        "unsupported_responses_item",
                        "function_call item contains unsupported fields",
                    ))?;
                    check_optional_item_meta(item).ok_or_else(invalid)?;
                    let call_id = item_obj
                        .get("call_id")
                        .and_then(V::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid)?;
                    if !seen_call_ids.insert(call_id.to_owned()) {
                        return Err(invalid());
                    }
                    let name = item_obj
                        .get("name")
                        .and_then(V::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid)?;
                    let raw_args = item_obj
                        .get("arguments")
                        .and_then(V::as_str)
                        .ok_or_else(invalid)?;
                    let parsed = arguments(raw_args).ok_or_else(invalid)?;
                    push_anthropic_blocks(
                        &mut messages,
                        "assistant",
                        vec![
                            json!({"type": "tool_use", "id": call_id, "name": name, "input": parsed}),
                        ],
                    );
                }
                Some("function_call_output") => {
                    fields(item, "type call_id output id status").ok_or((
                        "unsupported_responses_item",
                        "function_call_output item contains unsupported fields",
                    ))?;
                    check_optional_item_meta(item).ok_or_else(invalid)?;
                    let call_id = item_obj
                        .get("call_id")
                        .and_then(V::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid)?;
                    let output_val = item_obj.get("output").ok_or_else(invalid)?;
                    let output_text = extract_responses_input_text(output_val, false).ok_or((
                        "unsupported_responses_item",
                        "only text function_call_output payloads can be translated to Anthropic Messages",
                    ))?;
                    push_anthropic_blocks(
                        &mut messages,
                        "user",
                        vec![
                            json!({"type": "tool_result", "tool_use_id": call_id, "content": output_text}),
                        ],
                    );
                }
                Some("item_reference") => {
                    return Err((
                        "unsupported_stateful_responses",
                        "item_reference is stateful and cannot be translated to Anthropic Messages",
                    ));
                }
                Some(_) => {
                    return Err((
                        "unsupported_responses_item",
                        "input contains item types that cannot be equivalently translated to Anthropic Messages",
                    ));
                }
            }
        }
    } else {
        return Err(invalid());
    }

    if messages.is_empty() {
        return Err(invalid());
    }
    if !system_parts.is_empty() {
        out.insert("system".into(), json!(system_parts.join("\n\n")));
    }
    out.insert("messages".into(), V::Array(messages));
    Ok((V::Object(out).to_string().into(), stream))
}

fn responses_stop_status(v: &V, tools: bool) -> Option<(&'static str, Option<&'static str>)> {
    match v.as_str()? {
        "end_turn" | "stop_sequence" if !tools => Some(("completed", None)),
        "tool_use" if tools => Some(("completed", None)),
        "max_tokens" => Some(("incomplete", Some("max_output_tokens"))),
        "refusal" if !tools => Some(("incomplete", Some("content_filter"))),
        _ => None,
    }
}

fn responses_usage_json(input: u64, output: u64) -> V {
    json!({
        "input_tokens": input,
        "output_tokens": output,
        "total_tokens": input.saturating_add(output),
    })
}

fn responses_object(
    id: &str,
    model: &str,
    status: &str,
    incomplete_reason: Option<&str>,
    output: Vec<V>,
    usage: Option<V>,
) -> V {
    let mut obj = json!({
        "id": id,
        "object": "response",
        "created_at": 0,
        "status": status,
        "error": null,
        "incomplete_details": incomplete_reason.map(|r| json!({"reason": r})),
        "model": model,
        "output": output,
    });
    if let Some(u) = usage {
        obj["usage"] = u;
    }
    obj
}

fn responses_answer(v: V) -> Option<V> {
    if v.get("error").is_some()
        || v["type"].as_str() != Some("message")
        || v["role"].as_str() != Some("assistant")
    {
        return None;
    }
    let id = v["id"].as_str().filter(|s| !s.is_empty())?;
    let model = v["model"].as_str().filter(|s| !s.is_empty())?;
    let blocks = v["content"].as_array()?;
    if blocks.is_empty() {
        return None;
    }
    let mut output = Vec::with_capacity(blocks.len());
    let mut tool_ids = std::collections::HashSet::new();
    let mut has_tools = false;
    for (idx, b) in blocks.iter().enumerate() {
        match b["type"].as_str()? {
            "text" => {
                let text = b["text"].as_str()?;
                output.push(json!({
                    "type": "message",
                    "id": format!("msg_{id}_{idx}"),
                    "status": "completed",
                    "role": "assistant",
                    "content": [{
                        "type": "output_text",
                        "text": text,
                        "annotations": [],
                    }],
                }));
            }
            "tool_use" => {
                let tid = b["id"].as_str()?;
                let name = b["name"].as_str()?;
                if tid.is_empty() || name.is_empty() || !tool_ids.insert(tid) {
                    return None;
                }
                b["input"].as_object()?;
                has_tools = true;
                output.push(json!({
                    "type": "function_call",
                    "id": format!("fc_{id}_{idx}"),
                    "call_id": tid,
                    "name": name,
                    "arguments": b["input"].to_string(),
                    "status": "completed",
                }));
            }
            _ => return None,
        }
    }
    let (status, incomplete_reason) = responses_stop_status(&v["stop_reason"], has_tools)?;
    let usage = match v.get("usage").filter(|x| !x.is_null()) {
        Some(u) => Some(responses_usage_json(
            u["input_tokens"].as_u64()?,
            u["output_tokens"].as_u64()?,
        )),
        None => None,
    };
    Some(responses_object(
        id,
        model,
        status,
        incomplete_reason,
        output,
        usage,
    ))
}

pub async fn responses_json_body(mut r: reqwest::Response) -> Option<Bytes> {
    let mut bytes = vec![];
    while let Some(b) = r.chunk().await.ok()? {
        if bytes.len() + b.len() > 4 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&b);
    }
    Some(
        responses_answer(serde_json::from_slice(&bytes).ok()?)?
            .to_string()
            .into(),
    )
}

enum ActiveResponsesBlock {
    Text {
        output_index: usize,
        item_id: String,
        text: String,
    },
    Tool {
        output_index: usize,
        item_id: String,
        call_id: String,
        name: String,
        args: String,
        initial_input: V,
        saw_delta: bool,
    },
}

#[derive(Default)]
struct ResponsesEvents {
    started: bool,
    id: String,
    model: String,
    seq: u64,
    next_block: usize,
    active: Option<ActiveResponsesBlock>,
    output: Vec<V>,
    text_bytes: usize,
    tool_count: usize,
    tool_ids: std::collections::HashSet<String>,
    tool_bytes: usize,
    fragments: usize,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    stop: Option<(&'static str, Option<&'static str>)>,
    done: bool,
}

impl ResponsesEvents {
    fn emit_event(&mut self, out: &mut String, event: &str, mut payload: V) {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("type".into(), json!(event));
            obj.insert("sequence_number".into(), json!(self.seq));
        }
        self.seq += 1;
        out.push_str(&format!("event: {event}\ndata: {payload}\n\n"));
    }

    fn push(&mut self, raw: &[u8]) -> Option<String> {
        let s = std::str::from_utf8(raw)
            .ok()?
            .trim_start_matches('\u{feff}');
        let data = s
            .split(['\r', '\n'])
            .filter_map(|l| {
                l.strip_prefix("data:")
                    .map(|v| v.strip_prefix(' ').unwrap_or(v))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = String::new();
        if data.is_empty() {
            return Some(out);
        }
        let v: V = serde_json::from_str(&data).ok()?;
        let kind = v["type"].as_str()?;
        match kind {
            "ping" => Some(out),
            "error" => None,
            "message_start" => {
                if self.started {
                    return None;
                }
                let msg = &v["message"];
                if msg["type"].as_str() != Some("message")
                    || msg["role"].as_str() != Some("assistant")
                {
                    return None;
                }
                let id = msg["id"].as_str().filter(|s| !s.is_empty())?;
                let model = msg["model"].as_str().filter(|s| !s.is_empty())?;
                self.id = id.to_owned();
                self.model = model.to_owned();
                if let Some(u) = msg.get("usage").filter(|x| !x.is_null()) {
                    if let Some(i) = u["input_tokens"].as_u64() {
                        self.input_tokens = Some(i);
                    }
                    if let Some(o) = u["output_tokens"].as_u64() {
                        self.output_tokens = Some(o);
                    }
                }
                self.started = true;
                let resp =
                    responses_object(&self.id, &self.model, "in_progress", None, vec![], None);
                self.emit_event(&mut out, "response.created", json!({"response": resp}));
                let resp2 =
                    responses_object(&self.id, &self.model, "in_progress", None, vec![], None);
                self.emit_event(&mut out, "response.in_progress", json!({"response": resp2}));
                Some(out)
            }
            "content_block_start" => {
                if !self.started || self.stop.is_some() || self.active.is_some() {
                    return None;
                }
                let idx = usize::try_from(v["index"].as_u64()?).ok()?;
                if idx != self.next_block || idx >= 256 {
                    return None;
                }
                self.next_block += 1;
                let cb = &v["content_block"];
                match cb["type"].as_str()? {
                    "text" => {
                        let initial = cb["text"].as_str()?;
                        self.text_bytes += initial.len();
                        if self.text_bytes > 4 * 1024 * 1024 {
                            return None;
                        }
                        let item_id = format!("msg_{}_{idx}", self.id);
                        self.emit_event(
                            &mut out,
                            "response.output_item.added",
                            json!({
                                "output_index": idx,
                                "item": {
                                    "type": "message",
                                    "id": item_id,
                                    "status": "in_progress",
                                    "role": "assistant",
                                    "content": [],
                                }
                            }),
                        );
                        self.emit_event(
                            &mut out,
                            "response.content_part.added",
                            json!({
                                "item_id": item_id,
                                "output_index": idx,
                                "content_index": 0,
                                "part": {
                                    "type": "output_text",
                                    "text": "",
                                    "annotations": [],
                                }
                            }),
                        );
                        if !initial.is_empty() {
                            self.emit_event(
                                &mut out,
                                "response.output_text.delta",
                                json!({
                                    "item_id": item_id,
                                    "output_index": idx,
                                    "content_index": 0,
                                    "delta": initial,
                                }),
                            );
                        }
                        self.active = Some(ActiveResponsesBlock::Text {
                            output_index: idx,
                            item_id,
                            text: initial.to_owned(),
                        });
                        Some(out)
                    }
                    "tool_use" => {
                        if self.tool_count >= 128 {
                            return None;
                        }
                        let call_id = cb["id"].as_str()?;
                        let name = cb["name"].as_str()?;
                        if call_id.is_empty()
                            || name.is_empty()
                            || !self.tool_ids.insert(call_id.to_owned())
                        {
                            return None;
                        }
                        let input = cb.get("input").cloned().unwrap_or_else(|| json!({}));
                        input.as_object()?;
                        self.tool_bytes += call_id.len() + name.len();
                        if self.tool_bytes > 1_048_576 {
                            return None;
                        }
                        self.tool_count += 1;
                        let item_id = format!("fc_{}_{idx}", self.id);
                        self.emit_event(
                            &mut out,
                            "response.output_item.added",
                            json!({
                                "output_index": idx,
                                "item": {
                                    "type": "function_call",
                                    "id": item_id,
                                    "call_id": call_id,
                                    "name": name,
                                    "arguments": "",
                                    "status": "in_progress",
                                }
                            }),
                        );
                        self.active = Some(ActiveResponsesBlock::Tool {
                            output_index: idx,
                            item_id,
                            call_id: call_id.to_owned(),
                            name: name.to_owned(),
                            args: String::new(),
                            initial_input: input,
                            saw_delta: false,
                        });
                        Some(out)
                    }
                    _ => None,
                }
            }
            "content_block_delta" => {
                if !self.started || self.stop.is_some() {
                    return None;
                }
                let idx = usize::try_from(v["index"].as_u64()?).ok()?;
                let delta = &v["delta"];
                let active = self.active.as_mut()?;
                match (active, delta["type"].as_str()?) {
                    (
                        ActiveResponsesBlock::Text {
                            output_index,
                            item_id,
                            text,
                        },
                        "text_delta",
                    ) if *output_index == idx => {
                        let part = delta["text"].as_str()?;
                        if !part.is_empty() {
                            self.text_bytes += part.len();
                            if self.text_bytes > 4 * 1024 * 1024 {
                                return None;
                            }
                            text.push_str(part);
                            let id_clone = item_id.clone();
                            self.emit_event(
                                &mut out,
                                "response.output_text.delta",
                                json!({
                                    "item_id": id_clone,
                                    "output_index": idx,
                                    "content_index": 0,
                                    "delta": part,
                                }),
                            );
                        }
                        Some(out)
                    }
                    (
                        ActiveResponsesBlock::Tool {
                            output_index,
                            item_id,
                            args,
                            initial_input,
                            saw_delta,
                            ..
                        },
                        "input_json_delta",
                    ) if *output_index == idx => {
                        let part = delta["partial_json"].as_str()?;
                        if !part.is_empty() {
                            if !initial_input.as_object().is_some_and(|m| m.is_empty()) {
                                return None;
                            }
                            self.tool_bytes += part.len();
                            self.fragments += 1;
                            if self.tool_bytes > 1_048_576 || self.fragments > 16384 {
                                return None;
                            }
                            *saw_delta = true;
                            args.push_str(part);
                            let id_clone = item_id.clone();
                            self.emit_event(
                                &mut out,
                                "response.function_call_arguments.delta",
                                json!({
                                    "item_id": id_clone,
                                    "output_index": idx,
                                    "delta": part,
                                }),
                            );
                        }
                        Some(out)
                    }
                    _ => None,
                }
            }
            "content_block_stop" => {
                if !self.started || self.stop.is_some() {
                    return None;
                }
                let idx = usize::try_from(v["index"].as_u64()?).ok()?;
                let active = self.active.take()?;
                match active {
                    ActiveResponsesBlock::Text {
                        output_index,
                        item_id,
                        text,
                    } if output_index == idx => {
                        let part = json!({
                            "type": "output_text",
                            "text": text,
                            "annotations": [],
                        });
                        let item = json!({
                            "type": "message",
                            "id": item_id,
                            "status": "completed",
                            "role": "assistant",
                            "content": [part],
                        });
                        self.emit_event(
                            &mut out,
                            "response.output_text.done",
                            json!({
                                "item_id": item_id,
                                "output_index": idx,
                                "content_index": 0,
                                "text": text,
                            }),
                        );
                        self.emit_event(
                            &mut out,
                            "response.content_part.done",
                            json!({
                                "item_id": item_id,
                                "output_index": idx,
                                "content_index": 0,
                                "part": part,
                            }),
                        );
                        self.emit_event(
                            &mut out,
                            "response.output_item.done",
                            json!({
                                "output_index": idx,
                                "item": item,
                            }),
                        );
                        self.output.push(item);
                        Some(out)
                    }
                    ActiveResponsesBlock::Tool {
                        output_index,
                        item_id,
                        call_id,
                        name,
                        args,
                        initial_input,
                        saw_delta,
                    } if output_index == idx => {
                        let final_args = if saw_delta {
                            args
                        } else {
                            let serialized = initial_input.to_string();
                            self.emit_event(
                                &mut out,
                                "response.function_call_arguments.delta",
                                json!({
                                    "item_id": item_id,
                                    "output_index": idx,
                                    "delta": serialized,
                                }),
                            );
                            serialized
                        };
                        arguments(&final_args)?;
                        let item = json!({
                            "type": "function_call",
                            "id": item_id,
                            "call_id": call_id,
                            "name": name,
                            "arguments": final_args,
                            "status": "completed",
                        });
                        self.emit_event(
                            &mut out,
                            "response.function_call_arguments.done",
                            json!({
                                "item_id": item_id,
                                "output_index": idx,
                                "arguments": final_args,
                            }),
                        );
                        self.emit_event(
                            &mut out,
                            "response.output_item.done",
                            json!({
                                "output_index": idx,
                                "item": item,
                            }),
                        );
                        self.output.push(item);
                        Some(out)
                    }
                    _ => None,
                }
            }
            "message_delta" => {
                if !self.started || self.stop.is_some() || self.active.is_some() {
                    return None;
                }
                if self.output.is_empty() {
                    return None;
                }
                if let Some(u) = v.get("usage").filter(|x| !x.is_null()) {
                    if let Some(i) = u["input_tokens"].as_u64() {
                        self.input_tokens = Some(i);
                    }
                    if let Some(o) = u["output_tokens"].as_u64() {
                        self.output_tokens = Some(o);
                    }
                }
                let has_tools = self.tool_count > 0;
                self.stop = Some(responses_stop_status(
                    &v["delta"]["stop_reason"],
                    has_tools,
                )?);
                Some(out)
            }
            "message_stop" => {
                if !self.started || self.active.is_some() {
                    return None;
                }
                let (status, incomplete_reason) = self.stop?;
                let usage = match (self.input_tokens, self.output_tokens) {
                    (Some(i), Some(o)) => Some(responses_usage_json(i, o)),
                    _ => None,
                };
                let resp = responses_object(
                    &self.id,
                    &self.model,
                    status,
                    incomplete_reason,
                    std::mem::take(&mut self.output),
                    usage,
                );
                let terminal = if status == "completed" {
                    "response.completed"
                } else {
                    "response.incomplete"
                };
                self.emit_event(&mut out, terminal, json!({"response": resp}));
                self.done = true;
                Some(out)
            }
            _ => None,
        }
    }
}

pub fn responses_stream(
    input: impl Stream<Item = io::Result<Chunk>> + Send,
) -> impl Stream<Item = io::Result<Chunk>> + Send {
    async_stream::stream! {
        pin_mut!(input);
        let mut state = ResponsesEvents::default();
        while let Some(Ok(mut chunk)) = input.next().await {
            let Some(out) = state.push(&chunk.bytes) else { break };
            chunk.bytes = out.into();
            yield Ok(chunk);
            if state.done { return }
        }
        yield Ok(Chunk::from(Bytes::from_static(b"event: error\ndata: {\"type\":\"error\",\"code\":\"upstream_stream_error\",\"message\":\"Invalid or interrupted upstream stream\",\"param\":null}\n\n")));
        yield Err(io::Error::other("incomplete messages stream"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_data_never_completes() {
        for data in ["data: [DONE]", "data: nonsense", "data: {\"error\":{}}"] {
            assert!(Events::default().push(data.as_bytes()).is_none());
        }
        assert!(arguments("{").is_none());
        assert!(answer(json!({"choices":[]})).is_none());
        let v = json!({"model":"m","max_tokens":1,"messages":[{"role":"user","content":[{"type":"image"}]}]});
        assert!(request(&v.to_string().into()).is_none());
    }

    #[tokio::test]
    async fn errors_and_truncation_cannot_emit_success() {
        let start=Bytes::from_static(br#"data: {"id":"i","model":"m","choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#);
        for suffix in [
            vec![],
            vec![Err(io::Error::other("disconnect"))],
            vec![Ok(Chunk::from(Bytes::from_static(
                br#"data: {"error":{"message":"private"}}"#,
            )))],
        ] {
            let chunks = std::iter::once(Ok(Chunk::from(start.clone()))).chain(suffix);
            let result = stream(futures_util::stream::iter(chunks))
                .collect::<Vec<_>>()
                .await;
            assert!(result.last().unwrap().is_err());
            let body: String = result
                .iter()
                .flatten()
                .map(|c| std::str::from_utf8(&c.bytes).unwrap())
                .collect();
            assert!(body.contains("event: error"));
            assert!(!body.contains("message_stop") && !body.contains("private"));
        }
    }

    #[test]
    fn finish_requires_valid_arguments_for_every_tool() {
        for (finish, expected) in [("stop", "end_turn"), ("length", "max_tokens")] {
            let mut e = Events::default();
            let data = json!({"id":"i","model":"m","choices":[{"delta":{"content":"hello"},"finish_reason":finish}]});
            e.push(format!("data: {data}").as_bytes()).unwrap();
            assert!(e.push(b"data: [DONE]").unwrap().contains(expected));
        }
        let mut e = Events::default();
        let data = json!({"id":"i","model":"m","choices":[{"delta":{"tool_calls":[
            {"index":0,"id":"a","function":{"name":"get","arguments":"{}"}},
            {"index":1,"id":"b","function":{"name":"get","arguments":"{"}}
        ]},"finish_reason":"tool_calls"}]});
        assert!(e.push(format!("data: {data}").as_bytes()).is_none());
    }

    #[test]
    fn interleaved_metadata_and_argument_visibility() {
        let mut e = Events::default();
        let mut push = |call: V| {
            let v = json!({"id":"m","model":"m","choices":[{"delta":{"tool_calls":[call]}}]});
            e.push(format!("data: {v}").as_bytes()).unwrap()
        };
        assert!(
            !push(json!({"index":1,"id":"call_","function":{"name":"we"}}))
                .contains("content_block_start")
        );
        assert!(push(json!({"index":0,"id":"call_","function":{"name":"ti"}})).is_empty());
        assert!(
            push(json!({"index":1,"id":"B","function":{"name":"ather","arguments":"{"}}))
                .is_empty()
        );
        let first = push(json!({"index":0,"id":"A","function":{"name":"me","arguments":"{"}}));
        assert!(
            first.contains("call_A")
                && first.contains("time")
                && first.contains("input_json_delta")
        );
        assert!(push(json!({"index":1,"function":{"arguments":"}"}})).is_empty());
        assert!(push(json!({"index":0,"function":{"arguments":"}"}})).contains("input_json_delta"));
        let tail = e
            .push(br#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#)
            .unwrap();
        assert!(tail.contains("call_B") && tail.contains("weather"));
        assert_eq!(tail.matches("input_json_delta").count(), 2);
        assert!(!tail.contains("message_stop"));
        assert!(e.push(b"data: [DONE]").unwrap().contains("message_stop"));
    }

    #[test]
    fn chat_request_maps_system_tools_parallel_results_and_fails_closed() {
        let req = json!({
            "model": "claude-sonnet-4-5",
            "stream": true,
            "stream_options": {"include_usage": true},
            "stop": "END",
            "tool_choice": "required",
            "parallel_tool_calls": false,
            "tools": [{
                "type": "function",
                "function": {"name": "get_weather", "description": "Weather", "parameters": {"type": "object"}}
            }],
            "messages": [
                {"role": "system", "content": "Be brief."},
                {"role": "developer", "content": [{"type": "text", "text": "Use tools."}]},
                {"role": "user", "content": "NYC and SF?"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"NYC\"}"}},
                    {"id": "c2", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": "sunny"},
                {"role": "tool", "tool_call_id": "c2", "content": "foggy"}
            ]
        });
        let (bytes, stream, include_usage) = chat_request(&req.to_string().into()).unwrap();
        assert!(stream && include_usage);
        let out: V = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(out["max_tokens"], 4096);
        assert_eq!(out["system"], "Be brief.\n\nUse tools.");
        assert_eq!(out["stop_sequences"], json!(["END"]));
        assert_eq!(
            out["tool_choice"],
            json!({"type": "any", "disable_parallel_tool_use": true})
        );
        assert_eq!(out["tools"][0]["name"], "get_weather");
        assert_eq!(out["tools"][0]["input_schema"], json!({"type": "object"}));
        // Consecutive tool results are merged into a single Anthropic user message.
        let msgs = out["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[2]["role"], "user");
        assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][0]["tool_use_id"], "c1");
        assert_eq!(msgs[2]["content"][1]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][1]["tool_use_id"], "c2");

        // Fail closed on unsupported or invalid fields.
        for bad in [
            json!({"model":"m","max_tokens":0,"messages":[{"role":"user","content":"hi"}]}),
            json!({"model":"m","n":2,"messages":[{"role":"user","content":"hi"}]}),
            json!({"model":"m","response_format":{"type":"json_object"},"messages":[{"role":"user","content":"hi"}]}),
            json!({"model":"m","stream":false,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}),
            json!({"model":"m","messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"x"}}]}]}),
            json!({"model":"m","messages":[{"role":"user","content":"hi"},{"role":"system","content":"late"}]}),
            json!({"model":"m","tools":[{"type":"function","function":{"name":"f","strict":true}}],"messages":[{"role":"user","content":"hi"}]}),
        ] {
            assert!(chat_request(&bad.to_string().into()).is_none(), "{bad}");
        }
    }

    #[test]
    fn chat_stream_maps_parallel_tools_usage_and_stop_reasons() {
        let mut e = ChatEvents::new(true);
        let mut all = String::new();
        for ev in [
            json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[],"stop_reason":null,"usage":{"input_tokens":12,"output_tokens":1}}}),
            json!({"type":"ping"}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Checking"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"weather","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"NYC\"}"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t2","name":"time","input":{}}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":9}}),
            json!({"type":"message_stop"}),
        ] {
            all.push_str(&e.push(format!("data: {ev}").as_bytes()).unwrap());
        }
        assert!(e.done);
        let lines: Vec<&str> = all
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .collect();
        assert_eq!(*lines.last().unwrap(), "[DONE]");
        let chunks: Vec<V> = lines[..lines.len() - 1]
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
        assert_eq!(chunks[1]["choices"][0]["delta"]["content"], "Checking");
        // Tool 0 (from Anthropic block 1)
        assert_eq!(
            chunks[2]["choices"][0]["delta"]["tool_calls"][0]["index"],
            0
        );
        assert_eq!(
            chunks[2]["choices"][0]["delta"]["tool_calls"][0]["id"],
            "t1"
        );
        assert_eq!(
            chunks[3]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            "{\"city\":"
        );
        assert_eq!(
            chunks[4]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            "\"NYC\"}"
        );
        // Tool 1 (from Anthropic block 2, empty input emits "{}")
        assert_eq!(
            chunks[5]["choices"][0]["delta"]["tool_calls"][0]["index"],
            1
        );
        assert_eq!(
            chunks[5]["choices"][0]["delta"]["tool_calls"][0]["id"],
            "t2"
        );
        assert_eq!(
            chunks[6]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            "{}"
        );
        // Finish + usage
        assert_eq!(chunks[7]["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(
            chunks[8]["usage"],
            json!({"prompt_tokens": 12, "completion_tokens": 9, "total_tokens": 21})
        );
    }

    #[tokio::test]
    async fn chat_stream_errors_truncation_and_bad_tool_json_never_done() {
        let start = Bytes::from_static(
            br#"data: {"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"c","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}"#,
        );
        let block = Bytes::from_static(
            br#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"f","input":{}}}"#,
        );
        let bad_json = Bytes::from_static(
            br#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}"#,
        );
        let stop_block = Bytes::from_static(br#"data: {"type":"content_block_stop","index":0}"#);
        for suffix in [
            vec![],
            vec![Err(io::Error::other("disconnect"))],
            vec![Ok(Chunk::from(Bytes::from_static(
                br#"data: {"type":"error","error":{"type":"api_error","message":"private"}}"#,
            )))],
            vec![
                Ok(Chunk::from(block)),
                Ok(Chunk::from(bad_json)),
                Ok(Chunk::from(stop_block)),
            ],
        ] {
            let chunks = std::iter::once(Ok(Chunk::from(start.clone()))).chain(suffix);
            let result = chat_stream(futures_util::stream::iter(chunks), true)
                .collect::<Vec<_>>()
                .await;
            assert!(result.last().unwrap().is_err());
            let body: String = result
                .iter()
                .flatten()
                .map(|c| std::str::from_utf8(&c.bytes).unwrap())
                .collect();
            assert!(body.contains("upstream_stream_error"));
            assert!(!body.contains("[DONE]") && !body.contains("private"));
        }
    }

    #[test]
    fn responses_request_maps_stateless_text_multi_tools_and_rejects_stateful() {
        let req = json!({
            "model": "claude-sonnet-4-5",
            "instructions": "Be concise.",
            "max_output_tokens": 512,
            "temperature": 0.2,
            "stream": true,
            "store": false,
            "background": false,
            "text": {"format": {"type": "text"}},
            "tool_choice": {"type": "function", "name": "get_weather"},
            "parallel_tool_calls": false,
            "tools": [
                {
                    "type": "function",
                    "name": "get_weather",
                    "description": "Weather lookup",
                    "strict": false,
                    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
                },
                {
                    "type": "function",
                    "name": "get_time"
                }
            ],
            "input": [
                {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "Use tools."}]},
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "NYC and SF?"}]},
                {"type": "message", "role": "assistant", "id": "msg_1", "status": "completed", "content": [{"type": "output_text", "text": "Checking", "annotations": []}]},
                {"type": "function_call", "id": "fc_1", "status": "completed", "call_id": "c1", "name": "get_weather", "arguments": "{\"city\":\"NYC\"}"},
                {"type": "function_call", "id": "fc_2", "status": "completed", "call_id": "c2", "name": "get_time", "arguments": "{}"},
                {"type": "function_call_output", "id": "fco_1", "call_id": "c1", "output": "sunny"},
                {"type": "function_call_output", "id": "fco_2", "call_id": "c2", "output": [{"type": "input_text", "text": "12:00"}]}
            ]
        });
        let (bytes, stream) = responses_request(&req.to_string().into()).unwrap();
        assert!(stream);
        let out: V = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(out["model"], "claude-sonnet-4-5");
        assert_eq!(out["max_tokens"], 512);
        assert_eq!(out["system"], "Be concise.\n\nUse tools.");
        assert_eq!(
            out["tool_choice"],
            json!({"type": "tool", "name": "get_weather", "disable_parallel_tool_use": true})
        );
        assert_eq!(out["tools"].as_array().unwrap().len(), 2);
        assert_eq!(out["tools"][0]["name"], "get_weather");
        assert_eq!(
            out["tools"][1]["input_schema"],
            json!({"type": "object", "properties": {}})
        );
        let msgs = out["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["role"], "user");
        // Assistant text + two parallel function_calls merged into one assistant message.
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["content"][0]["type"], "text");
        assert_eq!(msgs[1]["content"][1]["type"], "tool_use");
        assert_eq!(msgs[1]["content"][1]["id"], "c1");
        assert_eq!(msgs[1]["content"][2]["type"], "tool_use");
        assert_eq!(msgs[1]["content"][2]["id"], "c2");
        // Two parallel function_call_outputs merged into one user message.
        assert_eq!(msgs[2]["role"], "user");
        assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][0]["tool_use_id"], "c1");
        assert_eq!(msgs[2]["content"][1]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][1]["tool_use_id"], "c2");
        assert_eq!(msgs[2]["content"][1]["content"], "12:00");

        // Plain string input with default max_tokens.
        let (simple_bytes, simple_stream) =
            responses_request(&json!({"model": "m", "input": "hello"}).to_string().into()).unwrap();
        assert!(!simple_stream);
        let simple: V = serde_json::from_slice(&simple_bytes).unwrap();
        assert_eq!(simple["max_tokens"], 4096);
        assert_eq!(simple["messages"][0]["content"][0]["text"], "hello");

        // Stateful requests must be rejected with unsupported_stateful_responses.
        for stateful in [
            json!({"model": "m", "input": "hi", "previous_response_id": "resp_prev"}),
            json!({"model": "m", "input": "hi", "conversation": "conv_1"}),
            json!({"model": "m", "input": "hi", "store": true}),
            json!({"model": "m", "input": "hi", "background": true}),
            json!({"model": "m", "input": [{"type": "item_reference", "id": "item_1"}]}),
        ] {
            let (code, _) = responses_request(&stateful.to_string().into()).unwrap_err();
            assert_eq!(code, "unsupported_stateful_responses", "{stateful}");
        }

        // Unsupported / non-equivalent fields, tools, and items must never be silently dropped.
        for unsupported in [
            json!({"model": "m", "input": "hi", "reasoning": {"effort": "medium"}}),
            json!({"model": "m", "input": "hi", "include": ["reasoning.encrypted_content"]}),
            json!({"model": "m", "input": "hi", "text": {"verbosity": "low"}}),
            json!({"model": "m", "input": "hi", "text": {"format": {"type": "json_schema", "name": "x"}}}),
            json!({"model": "m", "input": "hi", "truncation": "auto"}),
            json!({"model": "m", "input": "hi", "metadata": {"k": "v"}}),
            json!({"model": "m", "input": "hi", "tools": [{"type": "web_search_preview"}]}),
            json!({"model": "m", "input": "hi", "tools": [{"type": "function", "name": "f", "strict": true}]}),
            json!({"model": "m", "input": [{"type": "reasoning", "summary": []}]}),
            json!({"model": "m", "input": [{"type": "message", "role": "user", "content": [{"type": "input_image", "image_url": "https://example.invalid/a.png"}]}]}),
            json!({"model": "m", "input": [{"type": "message", "role": "user", "content": "hi"}, {"type": "message", "role": "developer", "content": "late"}]}),
            json!({"model": "m", "input": "hi", "max_output_tokens": 0}),
            json!({"model": "m", "input": ""}),
        ] {
            assert!(
                responses_request(&unsupported.to_string().into()).is_err(),
                "{unsupported}"
            );
        }
    }

    #[tokio::test]
    async fn responses_stream_maps_lifecycle_parallel_tools_incomplete_and_passes_sse_validator() {
        let mut e = ResponsesEvents::default();
        let mut all = String::new();
        for ev in [
            json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[],"stop_reason":null,"usage":{"input_tokens":12,"output_tokens":1}}}),
            json!({"type":"ping"}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Checking"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"weather","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"NYC\"}"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t2","name":"time","input":{}}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":9}}),
            json!({"type":"message_stop"}),
        ] {
            all.push_str(&e.push(format!("data: {ev}").as_bytes()).unwrap());
        }
        assert!(e.done);

        // Emitted SSE must satisfy our own strict Responses SSE lifecycle validator.
        let validated: Vec<_> = sse::validated(
            futures_util::stream::iter([Ok(Bytes::from(all.clone()))]),
            sse::Mode::Responses,
            |reason| panic!("unexpected SSE validation error: {reason}"),
        )
        .collect()
        .await;
        assert!(validated.iter().all(Result::is_ok));

        let events: Vec<V> = all
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        for (i, ev) in events.iter().enumerate() {
            assert_eq!(ev["sequence_number"], i as u64);
        }
        assert_eq!(events.first().unwrap()["type"], "response.created");
        let last = events.last().unwrap();
        assert_eq!(last["type"], "response.completed");
        assert_eq!(last["response"]["status"], "completed");
        assert_eq!(last["response"]["output"].as_array().unwrap().len(), 3);
        assert_eq!(last["response"]["output"][0]["type"], "message");
        assert_eq!(last["response"]["output"][1]["call_id"], "t1");
        assert_eq!(
            last["response"]["output"][1]["arguments"],
            "{\"city\":\"NYC\"}"
        );
        assert_eq!(last["response"]["output"][2]["call_id"], "t2");
        assert_eq!(last["response"]["output"][2]["arguments"], "{}");
        assert_eq!(
            last["response"]["usage"],
            json!({"input_tokens": 12, "output_tokens": 9, "total_tokens": 21})
        );

        // max_tokens maps to response.incomplete.
        let mut inc = ResponsesEvents::default();
        let mut inc_all = String::new();
        for ev in [
            json!({"type":"message_start","message":{"id":"msg_2","type":"message","role":"assistant","model":"claude","content":[],"usage":{"input_tokens":4,"output_tokens":0}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"cut"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"max_tokens","stop_sequence":null},"usage":{"output_tokens":2}}),
            json!({"type":"message_stop"}),
        ] {
            inc_all.push_str(&inc.push(format!("data: {ev}").as_bytes()).unwrap());
        }
        assert!(inc.done);
        let inc_last: V = serde_json::from_str(
            inc_all
                .lines()
                .filter_map(|l| l.strip_prefix("data: "))
                .next_back()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(inc_last["type"], "response.incomplete");
        assert_eq!(inc_last["response"]["status"], "incomplete");
        assert_eq!(
            inc_last["response"]["incomplete_details"]["reason"],
            "max_output_tokens"
        );
    }

    #[test]
    fn responses_answer_maps_stop_reasons_and_fails_closed() {
        let refusal = responses_answer(json!({
            "id": "msg_r",
            "type": "message",
            "role": "assistant",
            "model": "claude",
            "content": [{"type": "text", "text": "cannot"}],
            "stop_reason": "refusal",
            "usage": {"input_tokens": 3, "output_tokens": 2}
        }))
        .unwrap();
        assert_eq!(refusal["status"], "incomplete");
        assert_eq!(refusal["incomplete_details"]["reason"], "content_filter");
        assert_eq!(refusal["usage"]["total_tokens"], 5);

        for bad in [
            json!({"id":"m","type":"message","role":"assistant","model":"c","content":[],"stop_reason":"end_turn"}),
            json!({"id":"m","type":"message","role":"assistant","model":"c","content":[{"type":"thinking","thinking":"..."}],"stop_reason":"end_turn"}),
            json!({"id":"m","type":"message","role":"assistant","model":"c","content":[
                {"type":"tool_use","id":"dup","name":"a","input":{}},
                {"type":"tool_use","id":"dup","name":"b","input":{}}
            ],"stop_reason":"tool_use"}),
        ] {
            assert!(responses_answer(bad).is_none());
        }
    }

    #[tokio::test]
    async fn responses_stream_errors_truncation_and_bad_tool_json_never_complete() {
        let start = Bytes::from_static(
            br#"data: {"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"c","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}"#,
        );
        let block = Bytes::from_static(
            br#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"f","input":{}}}"#,
        );
        let bad_json = Bytes::from_static(
            br#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}"#,
        );
        let stop_block = Bytes::from_static(br#"data: {"type":"content_block_stop","index":0}"#);
        for suffix in [
            vec![],
            vec![Err(io::Error::other("disconnect"))],
            vec![Ok(Chunk::from(Bytes::from_static(
                br#"data: {"type":"error","error":{"type":"api_error","message":"private"}}"#,
            )))],
            vec![
                Ok(Chunk::from(block)),
                Ok(Chunk::from(bad_json)),
                Ok(Chunk::from(stop_block)),
            ],
        ] {
            let chunks = std::iter::once(Ok(Chunk::from(start.clone()))).chain(suffix);
            let result = responses_stream(futures_util::stream::iter(chunks))
                .collect::<Vec<_>>()
                .await;
            assert!(result.last().unwrap().is_err());
            let body: String = result
                .iter()
                .flatten()
                .map(|c| std::str::from_utf8(&c.bytes).unwrap())
                .collect();
            assert!(body.contains("upstream_stream_error"));
            assert!(
                !body.contains("response.completed")
                    && !body.contains("response.incomplete")
                    && !body.contains("private")
            );
        }
    }
}
