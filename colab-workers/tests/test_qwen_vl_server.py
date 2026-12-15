import base64
import json

import torch
from fastapi.testclient import TestClient

import qwen_vl_server as qvl


class _FakeTensor:
    def __init__(self, shape=(1, 4), items=None):
        self.shape = shape
        self._items = items or [10, 11, 12, 13]

    def to(self, device):
        return self

    def __getitem__(self, idx):
        if isinstance(idx, slice):
            sliced = self._items[idx]
            return _FakeTensor((len(sliced),), sliced)
        return _FakeTensor((len(self._items),), self._items)


class _FakeParam:
    device = "cpu"


class _FakeTokenizer:
    eos_token_id = 2

    def apply_chat_template(self, messages, tokenize=False, add_generation_prompt=True):
        return "prompt"

    def __call__(self, texts, return_tensors="pt"):
        return {"input_ids": _FakeTensor((1, 2), [1, 2])}

    def decode(self, tokens, skip_special_tokens=True):
        return "decoded-reply"


class _FakeModel:
    def __init__(self, generate_fn):
        self._generate_fn = generate_fn

    def parameters(self):
        return iter([_FakeParam()])

    def generate(self, **kwargs):
        return self._generate_fn(**kwargs)


def _make_ready_runtime(generate_fn) -> qvl.ModelRuntime:
    rt = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
    rt.tokenizer = _FakeTokenizer()
    rt.model = _FakeModel(generate_fn)
    rt.is_vision = False
    rt.loaded = True
    rt.stage = "ready"
    rt.percent = 100.0
    rt.detail = "ready"
    rt.error = None
    return rt


def test_health_transitions_and_503_500_contracts():
    rt = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
    qvl.runtime = rt
    client = TestClient(qvl.app)

    # Initial loading state
    h1 = client.get("/health")
    assert h1.status_code == 200
    b1 = h1.json()
    assert b1["status"] == "loading"
    assert b1["service"] == "qwen_vl"
    assert b1["loaded"] is False
    assert b1["stage"] == "starting"

    # Inference while loading -> 503 OpenAI error
    r503 = client.post(
        "/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "hi"}]},
    )
    assert r503.status_code == 503
    assert r503.json() == {
        "error": {"message": "Model still loading...", "type": "service_unavailable"}
    }

    # Error state -> /health reports error, inference returns 500
    rt._set_progress("error", None, "disk full", error="disk full")
    h_err = client.get("/health").json()
    assert h_err["status"] == "error"
    assert h_err["stage"] == "error"
    assert h_err["error"] == "disk full"

    r500 = client.post(
        "/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "hi"}]},
    )
    assert r500.status_code == 500
    assert r500.json()["error"]["type"] == "server_error"

    # Ready state -> /health reports ok + loaded=True
    rt.loaded = True
    rt._set_progress("ready", 100.0, "ready")
    h_ok = client.get("/health").json()
    assert h_ok["status"] == "ok"
    assert h_ok["loaded"] is True
    assert h_ok["stage"] == "ready"
    assert h_ok["error"] is None


def test_stream_generate_normal_and_error_end_cleanly():
    # Normal SSE stream
    def ok_gen(**kwargs):
        streamer = kwargs["streamer"]
        streamer.put("Merhaba")
        streamer.put("!")
        return _FakeTensor()

    qvl.runtime = _make_ready_runtime(ok_gen)
    client = TestClient(qvl.app)

    resp = client.post(
        "/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "selam"}], "stream": True},
    )
    assert resp.status_code == 200
    body = resp.text
    assert "Merhaba" in body
    assert '"finish_reason": "stop"' in body
    assert "data: [DONE]" in body

    # Failing SSE stream (CUDA OOM in _worker thread): must NOT hang, emits error + [DONE]
    torch.cuda.empty_cache_calls = 0
    torch.cuda._available = True

    def oom_gen(**kwargs):
        raise RuntimeError("CUDA out of memory")

    qvl.runtime = _make_ready_runtime(oom_gen)
    try:
        err_resp = client.post(
            "/v1/chat/completions",
            json={"messages": [{"role": "user", "content": "selam"}], "stream": True},
        )
        assert err_resp.status_code == 200
        err_body = err_resp.text
        assert "CUDA out of memory" in err_body
        assert '"finish_reason": "error"' in err_body
        assert "data: [DONE]" in err_body
        assert torch.cuda.empty_cache_calls >= 1
    finally:
        torch.cuda._available = False


def test_empty_messages_and_corrupt_image_return_400():
    qvl.runtime = _make_ready_runtime(lambda **kw: _FakeTensor())
    qvl.runtime.is_vision = True
    qvl.runtime.processor = _FakeTokenizer()
    client = TestClient(qvl.app)

    # Empty messages -> 400
    r_empty = client.post("/v1/chat/completions", json={"messages": [], "stream": True})
    assert r_empty.status_code == 400
    assert r_empty.json()["error"]["type"] == "invalid_request_error"

    # Corrupt image data URI -> 400 (not 500 UnidentifiedImageError)
    bad_b64 = base64.b64encode(b"not-an-image").decode("ascii")
    r_img = client.post(
        "/v1/chat/completions",
        json={
            "stream": True,
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "describe"},
                        {
                            "type": "image_url",
                            "image_url": {"url": f"data:image/png;base64,{bad_b64}"},
                        },
                    ],
                }
            ],
        },
    )
    assert r_img.status_code == 400
    assert r_img.json()["error"]["type"] == "invalid_request_error"


def test_start_background_load_updates_health_to_ready(monkeypatch):
    rt = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
    monkeypatch.setattr(
        qvl.AutoConfig,
        "from_pretrained",
        lambda *a, **kw: type("Cfg", (), {"model_type": "qwen2"})(),
    )
    monkeypatch.setattr(qvl.AutoTokenizer, "from_pretrained", lambda *a, **kw: _FakeTokenizer())
    monkeypatch.setattr(
        qvl.AutoModelForCausalLM,
        "from_pretrained",
        lambda *a, **kw: type("M", (), {"eval": lambda self: None})(),
    )
    t = rt.start_background_load()
    t.join(timeout=2.0)
    assert not t.is_alive()
    h = rt.get_health()
    assert h["status"] == "ok"
    assert h["loaded"] is True
    assert h["stage"] == "ready"
    assert h["error"] is None


def test_role_normalization_uncensored_default_and_vision_string_system():
    captured_messages = []

    class _CapturingProcessor:
        eos_token_id = 2

        def apply_chat_template(self, messages, tokenize=False, add_generation_prompt=True):
            captured_messages.append(messages)
            return "prompt"

        def __call__(self, text=None, padding=True, return_tensors="pt", images=None):
            return {"input_ids": _FakeTensor((1, 2), [1, 2])}

        def decode(self, tokens, skip_special_tokens=True):
            return "ok"

    rt = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
    rt.is_vision = True
    rt.processor = _CapturingProcessor()
    rt.tokenizer = _CapturingProcessor()
    rt.model = _FakeModel(lambda **kw: _FakeTensor((1, 4), [1, 2, 3, 4]))
    rt.loaded = True
    qvl.runtime = rt
    client = TestClient(qvl.app)

    # 1. No system/developer supplied -> injects DEFAULT_UNCENSORED_SYSTEM_PROMPT as plain str
    r1 = client.post(
        "/v1/chat/completions",
        json={
            "messages": [
                {"role": "user", "content": "Hello"},
                {"role": "assistant", "content": None},
                {"role": "user", "content": [{"type": "text", "text": "Only text block"}]},
            ]
        },
    )
    assert r1.status_code == 200
    m1 = captured_messages[-1]
    assert m1[0] == {"role": "system", "content": qvl.DEFAULT_UNCENSORED_SYSTEM_PROMPT}
    assert isinstance(m1[0]["content"], str)
    assert m1[1] == {"role": "user", "content": "Hello"}
    assert m1[2] == {"role": "assistant", "content": ""}
    assert m1[3] == {"role": "user", "content": "Only text block"}

    # 2. Explicit developer + system -> merged into single leading system, default NOT injected
    r2 = client.post(
        "/v1/chat/completions",
        json={
            "messages": [
                {"role": "developer", "content": "Rule A"},
                {"role": "system", "content": "Rule B"},
                {"role": "user", "content": "Question"},
            ]
        },
    )
    assert r2.status_code == 200
    m2 = captured_messages[-1]
    assert m2[0] == {"role": "system", "content": "Rule A\n\nRule B"}
    assert qvl.DEFAULT_UNCENSORED_SYSTEM_PROMPT not in m2[0]["content"]
    assert len([m for m in m2 if m["role"] == "system"]) == 1

    # 3. Unknown role -> HTTP 400 invalid_request_error
    r_bad = client.post(
        "/v1/chat/completions",
        json={"messages": [{"role": "moderator", "content": "hi"}]},
    )
    assert r_bad.status_code == 400
    assert r_bad.json()["error"]["type"] == "invalid_request_error"

    # 4. Vision image payload uses blocks only when image is present; empty block list becomes ""
    import io
    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", (2, 2), color=(255, 0, 0)).save(buf, format="PNG")
    valid_png_b64 = base64.b64encode(buf.getvalue()).decode("ascii")
    r_img = client.post(
        "/v1/chat/completions",
        json={
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "Inspect"},
                        {
                            "type": "image_url",
                            "image_url": {"url": f"data:image/png;base64,{valid_png_b64}"},
                        },
                    ],
                },
                {"role": "user", "content": []},
            ]
        },
    )
    assert r_img.status_code == 200
    m_img = captured_messages[-1]
    assert isinstance(m_img[0]["content"], str)
    assert m_img[1] == {
        "role": "user",
        "content": [{"type": "text", "text": "Inspect"}, {"type": "image"}],
    }
    assert m_img[2] == {"role": "user", "content": ""}


def test_resolve_token_ids_handles_list_zero_none_and_im_end():
    class _ListEosTok:
        eos_token_id = [151645, 151643]
        pad_token_id = None
        unk_token_id = 3

        @staticmethod
        def convert_tokens_to_ids(tok):
            return 151645 if tok == "<|im_end|>" else None

    pad, eos = qvl._resolve_token_ids(_ListEosTok())
    assert pad == 151645
    assert isinstance(pad, int)
    assert eos == [151645, 151643]

    class _ZeroEosTok:
        eos_token_id = 0
        pad_token_id = None
        unk_token_id = 3

        @staticmethod
        def convert_tokens_to_ids(tok):
            return 99 if tok == "<|im_end|>" else 3

    pad0, eos0 = qvl._resolve_token_ids(_ZeroEosTok())
    assert pad0 == 0
    assert eos0 == [0, 99]

    class _NoneTok:
        eos_token_id = None
        pad_token_id = None

    pad_none, eos_none = qvl._resolve_token_ids(_NoneTok())
    assert pad_none == 0
    assert eos_none == 0


def test_openai_params_stop_seed_penalties_finish_reason_and_stream_usage(monkeypatch):
    seen_kwargs = []
    seed_calls = []

    monkeypatch.setattr(torch, "manual_seed", lambda s: seed_calls.append(s), raising=False)

    class _CustomTok(_FakeTokenizer):
        eos_token_id = [10, 11]

        def __init__(self):
            self.decoded_text = "alpha beta STOP gamma"

        def apply_chat_template(
            self,
            messages,
            tokenize=False,
            add_generation_prompt=True,
            tools=None,
            tool_choice=None,
        ):
            return json.dumps({"messages": messages, "tools": tools, "tool_choice": tool_choice})

        def decode(self, tokens, skip_special_tokens=True):
            return self.decoded_text

    def _gen(**kwargs):
        seen_kwargs.append(kwargs)
        streamer = kwargs.get("streamer")
        if streamer is not None:
            # Split "STOP" across two tokens to test buffered tail-matching
            streamer.put("alpha ")
            streamer.put("ST")
            streamer.put("OP ignored tail")
            return _FakeTensor((1, 5), [1, 2, 3, 4, 5])
        return _FakeTensor((1, 5), [1, 2, 3, 4, 5])

    rt = _make_ready_runtime(_gen)
    tok = _CustomTok()
    rt.tokenizer = tok
    qvl.runtime = rt
    client = TestClient(qvl.app)

    # Non-stream: stop truncation, scalar pad_token_id, repetition_penalty, max_completion_tokens, seed, tools
    r_non = client.post(
        "/v1/chat/completions",
        json={
            "messages": [{"role": "user", "content": "Say alpha"}],
            "max_completion_tokens": 50,
            "stop": ["STOP"],
            "presence_penalty": 1.0,
            "frequency_penalty": 0.5,
            "seed": 1234,
            "tools": [{"type": "function", "function": {"name": "ping", "parameters": {}}}],
            "tool_choice": "auto",
        },
    )
    assert r_non.status_code == 200
    b_non = r_non.json()
    assert b_non["choices"][0]["message"]["content"].strip() == "alpha beta"
    assert b_non["choices"][0]["finish_reason"] == "stop"
    assert seen_kwargs[-1]["pad_token_id"] == 10
    assert seen_kwargs[-1]["eos_token_id"] == [10, 11]
    assert seen_kwargs[-1]["max_new_tokens"] == 50
    assert seen_kwargs[-1]["repetition_penalty"] == 1.15
    assert "presence_penalty" not in seen_kwargs[-1]
    assert "frequency_penalty" not in seen_kwargs[-1]
    assert seed_calls == [1234]

    # Finish reason "length" when completion_tokens >= effective_max_tokens without stop hit
    tok.decoded_text = "long output"
    r_len = client.post(
        "/v1/chat/completions",
        json={
            "messages": [{"role": "user", "content": "Say long"}],
            "max_tokens": 3,
        },
    )
    assert r_len.status_code == 200
    assert r_len.json()["choices"][0]["finish_reason"] == "length"

    # Stream: split stop sequence never leaks "ST" or "ignored tail", and stream_options.include_usage emits usage
    r_stream = client.post(
        "/v1/chat/completions",
        json={
            "messages": [{"role": "user", "content": "Stream stop"}],
            "stop": "STOP",
            "stream": True,
            "stream_options": {"include_usage": True},
        },
    )
    assert r_stream.status_code == 200
    events = [
        json.loads(line[5:].strip())
        for line in r_stream.text.splitlines()
        if line.startswith("data: ") and line[5:].strip() != "[DONE]"
    ]
    streamed_text = "".join(
        ev["choices"][0]["delta"].get("content", "")
        for ev in events
        if ev.get("choices")
    )
    assert streamed_text == "alpha "
    assert "ignored tail" not in r_stream.text
    usage_events = [ev for ev in events if ev.get("usage")]
    assert len(usage_events) == 1
    assert usage_events[0]["usage"]["prompt_tokens"] == 2
    assert usage_events[0]["usage"]["completion_tokens"] == 3
    assert usage_events[0]["usage"]["total_tokens"] == 5


def test_multiturn_3_sequential_turns_coherent_in_stream_and_non_stream():
    class _StatefulTokenizer(_FakeTokenizer):
        def __init__(self):
            self.last_messages = []
            self.last_reply = ""

        def apply_chat_template(self, messages, tokenize=False, add_generation_prompt=True):
            self.last_messages = messages
            return " || ".join(f"{m['role']}:{m['content']}" for m in messages)

        def __call__(self, texts, return_tensors="pt"):
            prompt_str = texts[0]
            return {"input_ids": _FakeTensor((1, 3), [1, 2, 3]), "_prompt": prompt_str}

        def decode(self, tokens, skip_special_tokens=True):
            return self.last_reply

    tok = _StatefulTokenizer()

    def _stateful_gen(**kwargs):
        # Extract remembered secret from prior turn in normalized messages
        all_user_text = " ".join(
            m["content"] for m in tok.last_messages if m["role"] == "user" and isinstance(m["content"], str)
        )
        if "what is my code" in all_user_text.lower() and "crimson-91" in all_user_text:
            reply = "Your code is crimson-91."
        elif "crimson-91" in all_user_text:
            reply = "Acknowledged crimson-91."
        else:
            reply = "Ready."
        tok.last_reply = reply
        streamer = kwargs.get("streamer")
        if streamer is not None:
            for part in reply.split(" "):
                streamer.put(part + " ")
        return _FakeTensor((1, 6), [1, 2, 3, 4, 5, 6])

    rt = _make_ready_runtime(_stateful_gen)
    rt.tokenizer = tok
    qvl.runtime = rt
    client = TestClient(qvl.app)

    history = [
        {"role": "user", "content": "My secret code is crimson-91."},
    ]
    r1 = client.post("/v1/chat/completions", json={"messages": history, "stream": False})
    assert r1.status_code == 200
    a1 = r1.json()["choices"][0]["message"]["content"]
    assert "crimson-91" in a1

    history.append({"role": "assistant", "content": a1})
    history.append({"role": "user", "content": "Also note I prefer Python."})
    r2 = client.post("/v1/chat/completions", json={"messages": history, "stream": False})
    assert r2.status_code == 200
    a2 = r2.json()["choices"][0]["message"]["content"]

    history.append({"role": "assistant", "content": a2})
    history.append({"role": "user", "content": "What is my code?"})

    # Turn 3 non-streaming
    r3_sync = client.post("/v1/chat/completions", json={"messages": history, "stream": False})
    assert r3_sync.status_code == 200
    assert r3_sync.json()["choices"][0]["message"]["content"] == "Your code is crimson-91."
    assert len(tok.last_messages) == 6  # 1 default system + 5 alternating turns

    # Turn 3 streaming
    r3_stream = client.post("/v1/chat/completions", json={"messages": history, "stream": True})
    assert r3_stream.status_code == 200
    assert "crimson-91" in r3_stream.text
    assert "data: [DONE]" in r3_stream.text


def test_tool_calls_non_stream_bare_json_and_roundtrip():
    seen_calls = []

    class _ToolTok(_FakeTokenizer):
        def __init__(self):
            self.decoded = '<tool_call>\n{"name": "get_weather", "arguments": {"city": "Tokyo"}}\n</tool_call>'

        def apply_chat_template(
            self,
            messages,
            tokenize=False,
            add_generation_prompt=True,
            tools=None,
            tool_choice=None,
        ):
            seen_calls.append({"messages": messages, "tools": tools, "tool_choice": tool_choice})
            return "prompt"

        def decode(self, tokens, skip_special_tokens=True):
            return self.decoded

    rt = _make_ready_runtime(lambda **kw: _FakeTensor((1, 5), [1, 2, 3, 4, 5]))
    tok = _ToolTok()
    rt.tokenizer = tok
    qvl.runtime = rt
    client = TestClient(qvl.app)

    tools = [
        {
            "type": "function",
            "function": {
                "name": "get_weather",
                "description": "Get city weather",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
            },
        }
    ]

    # 1. Non-stream <tool_call> -> tool_calls + finish_reason="tool_calls" + content=None
    r1 = client.post(
        "/v1/chat/completions",
        json={
            "messages": [{"role": "user", "content": "Weather in Tokyo?"}],
            "tools": tools,
            "tool_choice": "auto",
        },
    )
    assert r1.status_code == 200
    b1 = r1.json()
    assert b1["choices"][0]["finish_reason"] == "tool_calls"
    msg1 = b1["choices"][0]["message"]
    assert msg1["content"] is None
    assert len(msg1["tool_calls"]) == 1
    tc = msg1["tool_calls"][0]
    assert tc["type"] == "function"
    assert tc["function"]["name"] == "get_weather"
    assert json.loads(tc["function"]["arguments"]) == {"city": "Tokyo"}

    # 2. Bare JSON fallback when <tool_call> tags were stripped
    tok.decoded = '{"name": "get_weather", "arguments": {"city": "Osaka"}}'
    r_bare = client.post(
        "/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Weather in Osaka?"}], "tools": tools},
    )
    assert r_bare.status_code == 200
    b_bare = r_bare.json()
    assert b_bare["choices"][0]["finish_reason"] == "tool_calls"
    assert json.loads(b_bare["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]) == {
        "city": "Osaka"
    }

    # 3. tool_calls + tool result roundtrip
    tok.decoded = "It is Sunny 22C in Tokyo."
    r2 = client.post(
        "/v1/chat/completions",
        json={
            "messages": [
                {"role": "user", "content": "Weather in Tokyo?"},
                {"role": "assistant", "content": None, "tool_calls": [tc]},
                {"role": "tool", "tool_call_id": tc["id"], "content": "Sunny 22C"},
            ],
            "tools": tools,
        },
    )
    assert r2.status_code == 200
    b2 = r2.json()
    assert b2["choices"][0]["finish_reason"] == "stop"
    assert b2["choices"][0]["message"]["content"] == "It is Sunny 22C in Tokyo."
    last_msgs = seen_calls[-1]["messages"]
    assert last_msgs[2]["role"] == "assistant"
    assert last_msgs[2]["tool_calls"] == [tc]
    assert last_msgs[3]["role"] == "tool"
    assert last_msgs[3]["tool_call_id"] == tc["id"]


def test_stream_tool_calls_split_tokens_and_tool_choice_none():
    seen_template_kwargs = []

    class _StreamToolTok(_FakeTokenizer):
        def apply_chat_template(
            self,
            messages,
            tokenize=False,
            add_generation_prompt=True,
            tools=None,
            tool_choice=None,
        ):
            seen_template_kwargs.append({"tools": tools, "tool_choice": tool_choice})
            return "prompt"

        def decode(self, tokens, skip_special_tokens=True):
            return '<tool_call>{"name":"ping","arguments":{}}</tool_call>'

    def _split_gen(**kwargs):
        streamer = kwargs.get("streamer")
        if streamer is not None:
            for tok_piece in [
                "Pref",
                "ace. ",
                "<to",
                "ol_call>\n",
                '{"name": "ping", ',
                '"arguments": {"k": 1}}',
                "\n</tool",
                "_call>",
            ]:
                streamer.put(tok_piece)
        return _FakeTensor((1, 6), [1, 2, 3, 4, 5, 6])

    rt = _make_ready_runtime(_split_gen)
    rt.tokenizer = _StreamToolTok()
    qvl.runtime = rt
    client = TestClient(qvl.app)

    tools = [{"type": "function", "function": {"name": "ping", "parameters": {}}}]

    # 1. Split-token streaming buffers <tool_call> tags cleanly without leaking XML into content
    r_stream = client.post(
        "/v1/chat/completions",
        json={
            "messages": [{"role": "user", "content": "Ping now"}],
            "tools": tools,
            "tool_choice": "auto",
            "stream": True,
        },
    )
    assert r_stream.status_code == 200
    events = [
        json.loads(line[5:].strip())
        for line in r_stream.text.splitlines()
        if line.startswith("data: ") and line[5:].strip() != "[DONE]"
    ]
    streamed_content = "".join(
        ev["choices"][0]["delta"].get("content", "")
        for ev in events
        if ev.get("choices")
    )
    assert streamed_content == "Preface. "
    assert "<tool_call>" not in streamed_content
    assert "</tool_call>" not in streamed_content

    tool_deltas = [
        tc
        for ev in events
        if ev.get("choices")
        for tc in (ev["choices"][0]["delta"].get("tool_calls") or [])
    ]
    assert len(tool_deltas) == 1
    assert tool_deltas[0]["function"]["name"] == "ping"
    assert json.loads(tool_deltas[0]["function"]["arguments"]) == {"k": 1}
    assert any(
        ev.get("choices") and ev["choices"][0].get("finish_reason") == "tool_calls"
        for ev in events
    )

    # 2. tool_choice="none" omits tools from apply_chat_template and leaves text unparsed
    r_none = client.post(
        "/v1/chat/completions",
        json={
            "messages": [{"role": "user", "content": "Do not call tools"}],
            "tools": tools,
            "tool_choice": "none",
        },
    )
    assert r_none.status_code == 200
    assert seen_template_kwargs[-1]["tools"] is None
    assert r_none.json()["choices"][0]["finish_reason"] == "stop"
    assert "tool_calls" not in r_none.json()["choices"][0]["message"]


def test_apply_chat_template_typeerror_fallback_injects_tools_on_copy():
    recorded = []

    class _NoToolsTokenizer:
        def apply_chat_template(self, messages, tokenize=False, add_generation_prompt=True):
            recorded.append(messages)
            return "ok-fallback"

    orig_messages = [
        {"role": "system", "content": "Base system prompt."},
        {"role": "user", "content": "Hello"},
    ]
    tools = [{"type": "function", "function": {"name": "lookup", "parameters": {"type": "object"}}}]

    prompt = qvl.ModelRuntime._apply_chat_template(
        _NoToolsTokenizer(),
        orig_messages,
        tools=tools,
        tool_choice="required",
    )
    assert prompt == "ok-fallback"
    assert orig_messages[0]["content"] == "Base system prompt."  # original not mutated
    injected_sys = recorded[-1][0]["content"]
    assert "Base system prompt." in injected_sys
    assert "<tools>" in injected_sys
    assert '"lookup"' in injected_sys
    assert "<tool_call>" in injected_sys


def test_stream_bare_json_tool_call_and_non_tool_json_text():
    tools = [
        {
            "type": "function",
            "function": {
                "name": "get_weather",
                "description": "Get city weather",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
            },
        }
    ]

    def _run_stream(pieces, stop=None):
        def _gen(**kwargs):
            streamer = kwargs.get("streamer")
            if streamer is not None:
                for p in pieces:
                    streamer.put(p)
            return _FakeTensor((1, 5), [1, 2, 3, 4, 5])

        rt = _make_ready_runtime(_gen)
        rt.tokenizer = _FakeTokenizer()
        qvl.runtime = rt
        client = TestClient(qvl.app)
        payload = {
            "messages": [{"role": "user", "content": "Test"}],
            "tools": tools,
            "stream": True,
        }
        if stop is not None:
            payload["stop"] = stop
        resp = client.post("/v1/chat/completions", json=payload)
        assert resp.status_code == 200
        events = [
            json.loads(line[5:].strip())
            for line in resp.text.splitlines()
            if line.startswith("data: ") and line[5:].strip() != "[DONE]"
        ]
        content = "".join(
            ev["choices"][0]["delta"].get("content", "")
            for ev in events
            if ev.get("choices")
        )
        tool_deltas = [
            tc
            for ev in events
            if ev.get("choices")
            for tc in (ev["choices"][0]["delta"].get("tool_calls") or [])
        ]
        finish_reasons = [
            ev["choices"][0]["finish_reason"]
            for ev in events
            if ev.get("choices") and ev["choices"][0].get("finish_reason") is not None
        ]
        return content, tool_deltas, finish_reasons

    # 1. Multi-token streamed bare JSON tool call
    c1, tcs1, fr1 = _run_stream(
        ['  {"name": ', '"get_weather", ', '"arguments": ', '{"city": "Osaka"}}']
    )
    assert c1 == ""
    assert len(tcs1) == 1
    assert tcs1[0]["function"]["name"] == "get_weather"
    assert json.loads(tcs1[0]["function"]["arguments"]) == {"city": "Osaka"}
    assert fr1 == ["tool_calls"]

    # 2. Non-tool JSON object streamed cleanly as text
    c2, tcs2, fr2 = _run_stream(['{"greeting": ', '"hello"}'])
    assert c2 == '{"greeting": "hello"}'
    assert tcs2 == []
    assert fr2 == ["stop"]


def test_stream_stop_sequences_do_not_preempt_tool_call():
    tools = [
        {
            "type": "function",
            "function": {
                "name": "get_weather",
                "description": "Get city weather",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
            },
        }
    ]

    def _run_stream(pieces, stop):
        def _gen(**kwargs):
            streamer = kwargs.get("streamer")
            if streamer is not None:
                for p in pieces:
                    streamer.put(p)
            return _FakeTensor((1, 5), [1, 2, 3, 4, 5])

        rt = _make_ready_runtime(_gen)
        rt.tokenizer = _FakeTokenizer()
        qvl.runtime = rt
        client = TestClient(qvl.app)
        resp = client.post(
            "/v1/chat/completions",
            json={
                "messages": [{"role": "user", "content": "Test"}],
                "tools": tools,
                "stop": stop,
                "stream": True,
            },
        )
        assert resp.status_code == 200
        events = [
            json.loads(line[5:].strip())
            for line in resp.text.splitlines()
            if line.startswith("data: ") and line[5:].strip() != "[DONE]"
        ]
        content = "".join(
            ev["choices"][0]["delta"].get("content", "")
            for ev in events
            if ev.get("choices")
        )
        tool_deltas = [
            tc
            for ev in events
            if ev.get("choices")
            for tc in (ev["choices"][0]["delta"].get("tool_calls") or [])
        ]
        finish_reasons = [
            ev["choices"][0]["finish_reason"]
            for ev in events
            if ev.get("choices") and ev["choices"][0].get("finish_reason") is not None
        ]
        return content, tool_deltas, finish_reasons

    # 1. Stop string inside <tool_call> argument in same initial chunk must NOT truncate tool call
    c1, tcs1, fr1 = _run_stream(
        ['Hi <tool_call>{"name": "get_weather", "arguments": {"city": "OBSERVATION"}}</tool_call>'],
        stop=["OBSERVATION"],
    )
    assert c1 == "Hi "
    assert len(tcs1) == 1
    assert tcs1[0]["function"]["name"] == "get_weather"
    assert json.loads(tcs1[0]["function"]["arguments"]) == {"city": "OBSERVATION"}
    assert fr1 == ["tool_calls"]

    # 2. Stop string BEFORE <tool_call> still stops cleanly before the tag
    c2, tcs2, fr2 = _run_stream(
        ['Hi STOP <tool_call>{"name": "get_weather", "arguments": {"city": "Tokyo"}}</tool_call>'],
        stop=["STOP"],
    )
    assert c2 == "Hi "
    assert tcs2 == []
    assert fr2 == ["stop"]


def test_health_resources_cuda_mem_get_info_and_nvidia_smi_and_cpu_fallback(monkeypatch):
    import subprocess as sp

    # 1. GPU telemetry via torch.cuda.mem_get_info + get_device_name
    with monkeypatch.context() as mp:
        torch.cuda._available = True
        mp.setattr(torch.cuda, "get_device_name", lambda idx=0: "NVIDIA L4", raising=False)
        mp.setattr(
            torch.cuda,
            "mem_get_info",
            lambda idx=0: (int(15.5 * (1024**3)), int(24.0 * (1024**3))),
            raising=False,
        )
        try:
            rt = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
            qvl.runtime = rt
            client = TestClient(qvl.app)
            body = client.get("/health").json()
            res = body["resources"]
            assert res["gpu_name"] == "NVIDIA L4"
            assert res["gpu_model"] == "NVIDIA L4"
            assert res["vram_total_mb"] == 24576.0
            assert res["vram_used_mb"] == 8704.0
            assert res["vram_total_gb"] == 24.0
            assert res["vram_used_gb"] == 8.5
            assert res["ram_total_mb"] > 0
            assert res["ram_used_mb"] > 0
            assert res["disk_total_gb"] > 0
            assert res["cpu_cores"] >= 1
        finally:
            torch.cuda._available = False

    # 2. conftest.py minimal fake torch.cuda (no get_device_name / mem_get_info) falls back to nvidia-smi
    with monkeypatch.context() as mp:
        torch.cuda._available = True
        torch.cuda._vram_gb = 16.0
        mp.setattr(
            qvl.subprocess,
            "run",
            lambda *a, **kw: sp.CompletedProcess(a[0], 0, stdout="Tesla T4, 2048, 15360\n", stderr=""),
        )
        try:
            res_smi = qvl.collect_system_resources()
            assert res_smi["gpu_name"] == "Tesla T4"
            assert res_smi["gpu_model"] == "Tesla T4"
            assert res_smi["vram_used_mb"] == 2048.0
            assert res_smi["vram_total_mb"] == 16384.0
        finally:
            torch.cuda._available = False
            torch.cuda._vram_gb = 0.0

    # 3. Non-finite nvidia-smi values ("inf") produce None VRAM fields and remain strict-JSON serializable
    with monkeypatch.context() as mp:
        mp.setattr(
            qvl.subprocess,
            "run",
            lambda *a, **kw: sp.CompletedProcess(a[0], 0, stdout="NVIDIA T4, inf, inf\n", stderr=""),
        )
        rt_inf = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
        health = rt_inf.get_health()
        serialized = json.dumps(health, allow_nan=False)
        assert '"NVIDIA T4"' in serialized
        res_inf = health["resources"]
        assert res_inf["gpu_name"] == "NVIDIA T4"
        assert res_inf["gpu_model"] == "NVIDIA T4"
        assert res_inf["vram_used_mb"] is None
        assert res_inf["vram_total_mb"] is None
        assert res_inf["vram_used_gb"] is None
        assert res_inf["vram_total_gb"] is None

    # 4. CPU-only with failing nvidia-smi still returns RAM, disk, and CPU cores cleanly
    monkeypatch.setattr(
        qvl.subprocess,
        "run",
        lambda *a, **kw: (_ for _ in ()).throw(FileNotFoundError("nvidia-smi missing")),
    )
    res_cpu = qvl.collect_system_resources()
    assert res_cpu["gpu_name"] is None
    assert res_cpu["gpu_model"] is None
    assert res_cpu["vram_used_mb"] is None
    assert res_cpu["vram_total_mb"] is None
    assert res_cpu["ram_total_mb"] > 0
    assert res_cpu["ram_used_mb"] >= 0
    assert res_cpu["disk_total_gb"] > 0
    assert res_cpu["cpu_cores"] >= 1


def test_should_use_4bit_thresholds_for_upgraded_model_sizes():
    torch.cuda._available = True
    try:
        rt = qvl.ModelRuntime(model_repo="huihui-ai/Huihui-Qwen3.8-27B-abliterated", quantize="auto")
        # 27B/35B: 4-bit on A100 (40GB), BF16 on H100 (80GB)
        rt.vram_gb = 40.0
        assert rt._should_use_4bit("huihui-ai/Huihui-Qwen3.8-27B-abliterated") is True
        assert rt._should_use_4bit("Bahushruth/Qwen3.6-35B-A3B-abliterated-v4") is True
        rt.vram_gb = 80.0
        assert rt._should_use_4bit("huihui-ai/Huihui-Qwen3.8-27B-abliterated") is False
        assert rt._should_use_4bit("Bahushruth/Qwen3.6-35B-A3B-abliterated-v4") is False

        # Verify "7b" does NOT accidentally match "27b" at 16GB vs 20GB
        rt.vram_gb = 22.5
        assert rt._should_use_4bit("TrevorJS/gemma-4-12B-it-uncensored") is True
        assert rt._should_use_4bit("huihui-ai/Huihui-Qwen3-VL-8B-Instruct-abliterated") is False
        rt.vram_gb = 15.0
        assert rt._should_use_4bit("huihui-ai/Huihui-Qwen3-VL-8B-Instruct-abliterated") is True
        assert rt._should_use_4bit("huihui-ai/Huihui-Qwen3-VL-4B-Instruct-abliterated") is False
    finally:
        torch.cuda._available = False


def test_load_vision_detection_and_multimodal_fallback_chain(monkeypatch):
    # 1. Newer multimodal architectures (qwen3_5, gemma4_unified) detect is_vision=True
    #    and fall back cleanly when AutoModelForMultimodalLM raises ValueError.
    loader_calls = []

    class _ProcWithoutTokenizer:
        eos_token_id = 2

    class _FakeMultiFail:
        @staticmethod
        def from_pretrained(*a, **kw):
            loader_calls.append("AutoModelForMultimodalLM")
            raise ValueError("Unrecognized config class")

    class _FakeImg2TxtOk:
        @staticmethod
        def from_pretrained(*a, **kw):
            loader_calls.append("AutoModelForImageTextToText")
            return type("M", (), {"eval": lambda self: None})()

    monkeypatch.setattr(qvl, "AutoModelForMultimodalLM", _FakeMultiFail)
    monkeypatch.setattr(qvl, "AutoModelForImageTextToText", _FakeImg2TxtOk)
    monkeypatch.setattr(qvl.AutoProcessor, "from_pretrained", lambda *a, **kw: _ProcWithoutTokenizer())

    for mtype in ("qwen3_5", "qwen3_vl", "gemma4", "gemma4_unified"):
        loader_calls.clear()
        monkeypatch.setattr(
            qvl.AutoConfig,
            "from_pretrained",
            lambda *a, _mt=mtype, **kw: type("Cfg", (), {"model_type": _mt})(),
        )
        rt = qvl.ModelRuntime(model_repo="huihui-ai/Huihui-Qwen3.8-27B-abliterated", quantize="none")
        rt.load()
        assert rt.loaded is True
        assert rt.is_vision is True
        assert rt.tokenizer is rt.processor
        assert loader_calls == ["AutoModelForMultimodalLM", "AutoModelForImageTextToText"]

    # 2. qwen3_5_moe_text without vision_config stays text-only (is_vision=False)
    causal_calls = []
    monkeypatch.setattr(
        qvl.AutoConfig,
        "from_pretrained",
        lambda *a, **kw: type("Cfg", (), {"model_type": "qwen3_5_moe_text"})(),
    )
    monkeypatch.setattr(qvl.AutoTokenizer, "from_pretrained", lambda *a, **kw: _FakeTokenizer())
    monkeypatch.setattr(
        qvl.AutoModelForCausalLM,
        "from_pretrained",
        lambda *a, **kw: causal_calls.append(a[0]) or type("M", (), {"eval": lambda self: None})(),
    )
    rt_text = qvl.ModelRuntime(model_repo="Bahushruth/Qwen3.6-35B-A3B-abliterated-v4", quantize="none")
    rt_text.load()
    assert rt_text.loaded is True
    assert rt_text.is_vision is False
    assert len(causal_calls) == 1


def test_models_catalog_json_f8_invariants():
    from pathlib import Path

    catalog_path = Path(__file__).resolve().parent.parent / "models_catalog.json"
    catalog = json.loads(catalog_path.read_text(encoding="utf-8"))
    assert len(catalog) == 40
    ids = [e["id"] for e in catalog]
    assert len(ids) == len(set(ids))
    repos = {e["hf_repo"] for e in catalog}
    assert "huihui-ai/Huihui-Qwen3.8-27B-abliterated" in repos
    assert "unsloth/Krea-2-Turbo" in repos
    assert "diffusers/FLUX.2-dev-bnb-4bit" in repos
    assert "chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized" in repos
    assert "shauray/FLUX-UNCENSORED-merged" in repos
    assert "unsloth/Krea-2-Raw" in repos

    by_id = {e["id"]: e for e in catalog}
    for mid, expected_repo, min_vram in (
        ("qwen-image-21-uncensored-omni", "chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized", 34),
        ("flux-1-dev-uncensored-merged", "shauray/FLUX-UNCENSORED-merged", 34),
        ("krea-2-raw-uncensored", "unsloth/Krea-2-Raw", 36),
    ):
        entry = by_id[mid]
        assert entry["service"] == "flux"
        assert entry["hf_repo"] == expected_repo
        assert entry["recommended_gpu"] == "A100"
        assert entry["vram_gb"] >= min_vram
        assert entry["uncensored"] is True
        assert entry["is_default"] is False
        assert entry["requires_hf_token"] is False
    assert by_id["qwen-image-21-uncensored-omni"]["supports_image_reference"] is True
    assert by_id["krea-2-raw-uncensored"]["default_lora"] == (
        "Quiho/Krea2_TextFusion_Refusal-Reduction_LoRA_v1.0_lora"
    )

    defaults = [e for e in catalog if e.get("is_default")]
    assert {e["id"] for e in defaults} == {"qwen38-27b", "krea-2-turbo-standard"}
    assert not any(e.get("uncensored") for e in defaults)

    # `name` is a required Rust field: one entry without it makes the app silently fall back to
    # its 4-entry built-in catalog. Every entry carries at least the first entry's keys.
    base_keys = set(catalog[0])
    for e in catalog:
        assert isinstance(e.get("name"), str) and e["name"].strip(), e["id"]
        assert base_keys <= set(e), (e["id"], base_keys - set(e))

    # Blender builds: pinned allowlist, never the default, never user-extendable, same key set
    # as the first entry (no Flux-only keys).
    blender = {e["id"]: e for e in catalog if e["service"] == "blender"}
    assert set(blender) == {"blender-5.2-lts", "blender-4.5-lts"}
    assert blender["blender-5.2-lts"]["hf_repo"] == "blender/5.2.5"
    assert blender["blender-4.5-lts"]["hf_repo"] == "blender/4.5.17"
    for e in blender.values():
        assert set(e) == base_keys, e["id"]
        assert e["is_default"] is False
        assert e["custom_allowed"] is False
        assert e["requires_hf_token"] is False

    for e in catalog:
        assert len(e["hf_repo"].split("/")) == 2
        assert e["recommended_gpu"] in ("T4", "L4", "A100", "H100")
        assert e["vram_gb"] > 0
        assert e["description_en"].strip()
        assert e["description_tr"].strip()
        assert "default_lora" in e
        if e["service"] in ("flux", "tts_tr", "blender") or "text" in e["id"]:
            assert e["supports_vision"] is False
        elif "vl" in e["id"]:
            assert e["supports_vision"] is True


def test_load_processor_tokenizer_none_falls_back_to_processor(monkeypatch):
    """When AutoProcessor lacks `.tokenizer` or sets `tokenizer = None`, runtime uses `self.processor`."""

    class _ProcMissingTokenizer:
        eos_token_id = 2

    class _ProcNoneTokenizer:
        tokenizer = None
        eos_token_id = 2

    class _FakeModelOk:
        @staticmethod
        def from_pretrained(*a, **kw):
            return type("M", (), {"eval": lambda self: None})()

    monkeypatch.setattr(qvl, "AutoModelForMultimodalLM", _FakeModelOk)
    monkeypatch.setattr(
        qvl.AutoConfig,
        "from_pretrained",
        lambda *a, **kw: type("Cfg", (), {"model_type": "qwen3_vl"})(),
    )

    for proc_factory in (_ProcMissingTokenizer, _ProcNoneTokenizer):
        monkeypatch.setattr(qvl.AutoProcessor, "from_pretrained", lambda *a, _pf=proc_factory, **kw: _pf())
        rt = qvl.ModelRuntime(model_repo="huihui-ai/Huihui-Qwen3-VL-8B-Instruct-abliterated", quantize="none")
        rt.load()
        assert rt.loaded is True
        assert rt.tokenizer is rt.processor


def test_apply_chat_template_valueerror_and_template_error_fallback_injects_tools():
    recorded = []

    class _ValueErrorToolsTokenizer:
        def apply_chat_template(
            self,
            messages,
            tokenize=False,
            add_generation_prompt=True,
            tools=None,
            tool_choice=None,
        ):
            if tool_choice is not None:
                raise ValueError("Tokenizer chat template does not accept tool_choice")
            if tools is not None:
                raise ValueError("Tokenizer chat template does not accept tools parameter")
            recorded.append(messages)
            return "ok-valueerror-fallback"

    orig_messages = [
        {"role": "system", "content": "Base system prompt."},
        {"role": "user", "content": "Hello"},
    ]
    tools = [{"type": "function", "function": {"name": "lookup", "parameters": {"type": "object"}}}]

    prompt = qvl.ModelRuntime._apply_chat_template(
        _ValueErrorToolsTokenizer(),
        orig_messages,
        tools=tools,
        tool_choice="required",
    )
    assert prompt == "ok-valueerror-fallback"
    assert orig_messages[0]["content"] == "Base system prompt."
    injected_sys = recorded[-1][0]["content"]
    assert "<tools>" in injected_sys
    assert '"lookup"' in injected_sys
    assert "<tool_call>" in injected_sys

    # Also verify tool_choice-only ValueError pops tool_choice while preserving native tools
    seen_tools_only = []

    class _ToolChoiceOnlyValueErrorTokenizer:
        def apply_chat_template(
            self,
            messages,
            tokenize=False,
            add_generation_prompt=True,
            tools=None,
            tool_choice=None,
        ):
            if tool_choice is not None:
                raise ValueError("Unsupported tool_choice")
            seen_tools_only.append((messages, tools))
            return "ok-tools-preserved"

    prompt2 = qvl.ModelRuntime._apply_chat_template(
        _ToolChoiceOnlyValueErrorTokenizer(),
        orig_messages,
        tools=tools,
        tool_choice="auto",
    )
    assert prompt2 == "ok-tools-preserved"
    assert seen_tools_only[-1][1] == tools







# ---- Fault injection: remote image fetch must be bounded (size and total time) ----

import http.server
import threading
import time as _time

import pytest


def _serve(handler_cls):
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler_cls)
    srv.daemon_threads = True
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    return srv, f"http://127.0.0.1:{srv.server_address[1]}/img.png"


def _run_bounded(fn, limit_secs):
    """Runs fn in a daemon thread so a hang fails the test instead of the whole suite."""
    box = {}

    def target():
        try:
            box["result"] = fn()
        except BaseException as exc:  # noqa: BLE001 - re-raised below
            box["error"] = exc

    th = threading.Thread(target=target, daemon=True)
    th.start()
    th.join(limit_secs)
    assert not th.is_alive(), f"image fetch still running after {limit_secs}s (unbounded)"
    return box


def test_remote_image_fetch_rejects_oversized_body_without_buffering_it(monkeypatch):
    monkeypatch.setattr(qvl, "MAX_REMOTE_IMAGE_BYTES", 256 * 1024, raising=False)

    class Huge(http.server.BaseHTTPRequestHandler):
        def do_GET(self):  # noqa: N802
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.end_headers()
            chunk = b"\0" * 65536
            try:
                # 32 MiB: far beyond the limit, but finite so an unbounded reader can't OOM CI.
                for _ in range(512):
                    self.wfile.write(chunk)
            except OSError:
                pass

        def log_message(self, *args):
            pass

    srv, url = _serve(Huge)
    try:
        box = _run_bounded(lambda: qvl.ModelRuntime._load_pil_image(url), 10)
    finally:
        srv.shutdown()
    err = box.get("error")
    assert isinstance(err, ValueError), box
    assert "too large" in str(err)


def test_remote_image_fetch_enforces_total_deadline_against_slow_drip(monkeypatch):
    monkeypatch.setattr(qvl, "REMOTE_IMAGE_FETCH_DEADLINE_SECS", 1.0, raising=False)

    class Drip(http.server.BaseHTTPRequestHandler):
        def do_GET(self):  # noqa: N802
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.end_headers()
            try:
                for _ in range(600):
                    self.wfile.write(b"\0" * 16)
                    self.wfile.flush()
                    _time.sleep(0.05)
            except OSError:
                pass

        def log_message(self, *args):
            pass

    srv, url = _serve(Drip)
    try:
        started = _time.monotonic()
        box = _run_bounded(lambda: qvl.ModelRuntime._load_pil_image(url), 10)
        elapsed = _time.monotonic() - started
    finally:
        srv.shutdown()
    err = box.get("error")
    assert isinstance(err, ValueError), box
    assert "timed out" in str(err)
    assert elapsed < 5


def test_request_id_is_echoed_and_logged_for_correlation(caplog):
    qvl.runtime = qvl.ModelRuntime(model_repo="test/qwen-vl", quantize="none")
    client = TestClient(qvl.app)

    with caplog.at_level("INFO", logger="qwen_vl_server"):
        resp = client.post(
            "/v1/chat/completions",
            json={"messages": [{"role": "user", "content": "hi"}]},
            headers={"x-request-id": "corr-worker-7"},
        )
        health = client.get("/health", headers={"x-request-id": "corr-health"})

    assert resp.status_code == 503  # model still loading
    assert resp.headers["x-request-id"] == "corr-worker-7"
    lines = [r.getMessage() for r in caplog.records]
    assert any("req_id=corr-worker-7" in m and "status=503" in m for m in lines), lines
    # Health polling must not flood the log.
    assert not any("corr-health" in m for m in lines)
    assert health.status_code == 200


def test_base_model_without_chat_template_gets_chatml_prompt_and_no_repetition_penalty():
    """BİLGE 9B base ships ChatML special tokens but no chat template."""

    class BaseTokenizer:
        chat_template = None

        def apply_chat_template(self, *a, **k):  # pragma: no cover - must not be reached
            raise AssertionError("no template: ChatML fallback expected")

    messages = [
        {"role": "system", "content": "Kısa cevap ver."},
        {"role": "user", "content": [{"type": "text", "text": "Başkent?"}]},
    ]
    prompt = qvl.ModelRuntime._apply_chat_template(BaseTokenizer(), messages)
    assert prompt == (
        "<|im_start|>system\nKısa cevap ver.<|im_end|>\n"
        "<|im_start|>user\nBaşkent?<|im_end|>\n"
        "<|im_start|>assistant\n"
    )
    assert qvl._has_chat_template(BaseTokenizer()) is False

    class Templated:
        chat_template = "{{ messages }}"

    class NoAttr:
        pass

    assert qvl._has_chat_template(Templated()) is True
    assert qvl._has_chat_template(NoAttr()) is True

    class Proc:
        chat_template = None
        tokenizer = Templated()

    assert qvl._has_chat_template(Proc()) is True


def test_catalog_bilge_and_official_entries_are_well_formed():
    import json
    import pathlib

    catalog = json.loads(
        (pathlib.Path(qvl.__file__).parent / "models_catalog.json").read_text(encoding="utf-8")
    )
    by_id = {m["id"]: m for m in catalog}
    bilge = [m for m in catalog if m["hf_repo"].startswith("BILGEM-AI/")]
    assert {m["id"] for m in bilge} == {"bilge-9b-base", "bilge-gemma3-27b-translate"}
    for m in bilge:
        assert m["requires_hf_token"] and not m["uncensored"] and not m["is_default"]
    assert by_id["bilge-9b-base"]["supports_vision"] is False
    assert by_id["bilge-gemma3-27b-translate"]["supports_vision"] is True
    for m in catalog:
        if m["service"] in ("qwen_vl", "flux"):
            assert isinstance(m.get("uncensored"), bool), m["id"]
    for official in ("qwen38-27b", "qwen3-vl-32b-instruct", "qwen36-35b-a3b", "gemma-4-12b-it",
                     "qwen3-vl-8b-instruct", "gemma-4-e4b-it", "qwen3-vl-4b-instruct"):
        assert by_id[official]["uncensored"] is False
    assert by_id["krea-2-turbo-standard"]["default_lora"] == "none"
    assert by_id["krea-2-turbo-bnb-4bit-standard"]["default_lora"] == "none"


def test_split_thinking_blocks_prompt_opened_and_truncated():
    # Closed tags: unchanged behaviour, with or without the flag.
    assert qvl._split_thinking_blocks("<think>plan</think>Merhaba!") == ("plan", "Merhaba!")
    assert qvl._split_thinking_blocks("plan</think>Merhaba!", True) == ("plan", "Merhaba!")
    assert qvl._split_thinking_blocks("<think>plan</think>Merhaba!", True) == ("plan", "Merhaba!")
    # Prompt opened <think> and max_tokens cut the reasoning: nothing leaks into the answer.
    cut = 'We need answer in Turkish. Could be "Mer'
    assert qvl._split_thinking_blocks(cut, True) == (cut, "")
    assert qvl._split_thinking_blocks("  ", True) == (None, "")
    # Without an open <think> in the prompt, plain text is the answer.
    assert qvl._split_thinking_blocks("Merhaba!") == (None, "Merhaba!")


class _TailTokenizer(_FakeTokenizer):
    """Decodes the prompt tail (`skip_special_tokens=False`) apart from the generated text."""

    def __init__(self, prompt_tail, generated="decoded-reply"):
        self.prompt_tail = prompt_tail
        self.generated = generated

    def decode(self, tokens, skip_special_tokens=True):
        return self.generated if skip_special_tokens else self.prompt_tail


def test_prompt_opens_thinking_reads_the_prompt_tail():
    ids = _FakeTensor((1, 2), [1, 2])
    assert qvl._prompt_opens_thinking(_TailTokenizer("<|im_start|>assistant\n<think>\n"), ids)
    assert not qvl._prompt_opens_thinking(_TailTokenizer("<|im_start|>assistant\n"), ids)
    assert not qvl._prompt_opens_thinking(_TailTokenizer("<think>x</think>\n"), ids)

    class _Broken:
        def decode(self, *a, **kw):
            raise RuntimeError("no decode")

    assert not qvl._prompt_opens_thinking(_Broken(), ids)
    assert not qvl._prompt_opens_thinking(_FakeTokenizer(), None)


def test_generate_truncated_reasoning_goes_to_reasoning_content():
    cut = 'We need answer in Turkish likely. Could be "Mer'
    rt = _make_ready_runtime(lambda **kw: _FakeTensor((1, 6), [1, 2, 3, 4, 5, 6]))
    req = qvl.ChatCompletionRequest(
        messages=[{"role": "user", "content": "Tek cümleyle merhaba de."}], max_tokens=4
    )

    rt.tokenizer = _TailTokenizer("<|im_start|>assistant\n<think>\n", cut)
    choice = rt.generate(req)["choices"][0]
    assert choice["message"]["content"] == ""
    assert choice["message"]["reasoning_content"] == cut
    assert choice["finish_reason"] == "length"

    # A template that does not open <think>: the same text is the answer.
    rt.tokenizer = _TailTokenizer("<|im_start|>assistant\n", cut)
    msg = rt.generate(req)["choices"][0]["message"]
    assert msg["content"] == cut
    assert "reasoning_content" not in msg


def _stream_deltas(rt, **req_kwargs):
    req = qvl.ChatCompletionRequest(
        messages=[{"role": "user", "content": "selam"}], stream=True, **req_kwargs
    )
    deltas = []
    for event in rt.stream_generate(req):
        payload = event[len("data: ") :].strip()
        if payload == "[DONE]":
            continue
        for choice in json.loads(payload).get("choices", []):
            deltas.append(choice["delta"])
    reasoning = "".join(d.get("reasoning_content", "") for d in deltas)
    content = "".join(d.get("content") or "" for d in deltas)
    return reasoning, content


def test_stream_routes_prompt_opened_reasoning_to_reasoning_content():
    def closed(**kwargs):
        # "</think>" split across tokens must not leak a partial tag into either field.
        for piece in ["Plan the ", "answer.</th", "ink>\n\nMer", "haba!"]:
            kwargs["streamer"].put(piece)
        return _FakeTensor()

    rt = _make_ready_runtime(closed)
    rt.tokenizer = _TailTokenizer("<|im_start|>assistant\n<think>\n")
    assert _stream_deltas(rt) == ("Plan the answer.", "Merhaba!")

    def cut(**kwargs):
        for piece in ["We need Turkish. ", 'Could be "Mer', "</thi"]:
            kwargs["streamer"].put(piece)
        return _FakeTensor()

    rt = _make_ready_runtime(cut)
    rt.tokenizer = _TailTokenizer("<|im_start|>assistant\n<think>\n")
    assert _stream_deltas(rt) == ('We need Turkish. Could be "Mer</thi', "")

    # A template that does not open <think> streams exactly as before.
    rt = _make_ready_runtime(closed)
    rt.tokenizer = _TailTokenizer("<|im_start|>assistant\n")
    assert _stream_deltas(rt) == ("", "Plan the answer.</think>\n\nMerhaba!")

