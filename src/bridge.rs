//! Explicit Messages <-> Chat adapters. Unknown semantics fail closed.
use crate::{usage::Chunk, *};
use serde_json::Value as V;
use std::io;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    MessagesToChat,
    ChatToMessages,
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

pub fn mode_error(mode: Mode, status: StatusCode) -> Response {
    match mode {
        Mode::MessagesToChat => error(status),
        Mode::ChatToMessages => chat_error(status),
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
}
