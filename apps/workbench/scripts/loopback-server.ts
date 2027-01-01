import { createServer } from "node:http";
import type { IncomingMessage } from "node:http";

const portInput = process.env.PORT ?? process.argv[2] ?? "43117";
const trimmedPort = portInput.trim();
if (!/^\d+$/.test(trimmedPort)) {
  console.error(`LOOPBACK_ERROR invalid PORT ${JSON.stringify(portInput)}`);
  process.exit(1);
}
const port = Number(trimmedPort);
if (!Number.isInteger(port) || port < 0 || port > 65535) {
  console.error(`LOOPBACK_ERROR invalid PORT ${JSON.stringify(portInput)}`);
  process.exit(1);
}
let actualPort = port;
const host = "127.0.0.1";
const defaultModel = process.env.AGENTS_HUB_LOOPBACK_MODEL || "synthetic-model";

type Json = Record<string, unknown>;

function sse(data: unknown): string {
  return `data: ${JSON.stringify(data)}\n\n`;
}

function chatFrames(model: string): string[] {
  return [
    sse({
      id: "chatcmpl-loopback",
      object: "chat.completion.chunk",
      created: 0,
      model,
      choices: [
        { index: 0, delta: { role: "assistant", content: "loopback" }, finish_reason: null },
      ],
    }),
    sse({
      id: "chatcmpl-loopback",
      object: "chat.completion.chunk",
      created: 0,
      model,
      choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
    }),
    "data: [DONE]\n\n",
  ];
}

function chatJson(model: string): Json {
  return {
    id: "chatcmpl-loopback",
    object: "chat.completion",
    created: 0,
    model,
    choices: [
      { index: 0, message: { role: "assistant", content: "loopback" }, finish_reason: "stop" },
    ],
    usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
  };
}

function responseJson(model: string, status: string): Json {
  return {
    id: "resp_loopback",
    object: "response",
    status,
    model,
    output: [
      {
        id: "msg_loopback",
        type: "message",
        role: "assistant",
        status: "completed",
        content: [{ type: "output_text", text: "loopback", annotations: [] }],
      },
    ],
    usage: { input_tokens: 0, output_tokens: 0, total_tokens: 0 },
  };
}

function responsesFrames(model: string): string[] {
  return [
    sse({
      type: "response.created",
      response: { id: "resp_loopback", object: "response", status: "in_progress", model, output: [] },
      sequence_number: 0,
    }),
    sse({
      type: "response.output_text.delta",
      item_id: "msg_loopback",
      output_index: 0,
      content_index: 0,
      delta: "loopback",
      sequence_number: 1,
    }),
    sse({
      type: "response.output_text.done",
      item_id: "msg_loopback",
      output_index: 0,
      content_index: 0,
      text: "loopback",
      sequence_number: 2,
    }),
    sse({
      type: "response.completed",
      response: responseJson(model, "completed"),
      sequence_number: 3,
    }),
  ];
}

function messageJson(model: string, stopReason: string | null): Json {
  return {
    id: "msg_loopback",
    type: "message",
    role: "assistant",
    model,
    content: [{ type: "text", text: "loopback" }],
    stop_reason: stopReason,
    stop_sequence: null,
    usage: { input_tokens: 0, output_tokens: 1 },
  };
}

function messagesFrames(model: string): string[] {
  return [
    sse({ type: "message_start", message: messageJson(model, null) }),
    sse({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } }),
    sse({
      type: "content_block_delta",
      index: 0,
      delta: { type: "text_delta", text: "loopback" },
    }),
    sse({ type: "content_block_stop", index: 0 }),
    sse({
      type: "message_delta",
      delta: { stop_reason: "end_turn", stop_sequence: null },
      usage: { output_tokens: 1 },
    }),
    sse({ type: "message_stop" }),
  ];
}

async function readJson(request: IncomingMessage): Promise<Json> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of request) {
    const buffer = typeof chunk === "string" ? Buffer.from(chunk) : (chunk as Buffer);
    total += buffer.length;
    if (total > 1_048_576) throw new Error("request body exceeds 1 MiB");
    chunks.push(buffer);
  }
  if (chunks.length === 0) return {};
  const parsed: unknown = JSON.parse(Buffer.concat(chunks).toString("utf8"));
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("JSON object body required");
  }
  return parsed as Json;
}

const server = createServer(async (request, response) => {
  try {
    const method = request.method ?? "GET";
    const path = (request.url ?? "/").split("?")[0];
    if (method === "GET" && path === "/health") {
      response.writeHead(200, { "Content-Type": "application/json", "Cache-Control": "no-cache" });
      response.end(JSON.stringify({ ok: true, baseUrl: `http://${host}:${actualPort}/v1`, model: defaultModel }));
      return;
    }
    if (method === "GET" && path === "/v1/models") {
      response.writeHead(200, { "Content-Type": "application/json", "Cache-Control": "no-cache" });
      response.end(
        JSON.stringify({
          object: "list",
          data: [{ id: defaultModel, object: "model", created: 0, owned_by: "loopback" }],
        }),
      );
      return;
    }
    const generation =
      method === "POST" &&
      (path === "/v1/chat/completions" || path === "/v1/responses" || path === "/v1/messages");
    if (!generation) {
      response.writeHead(404, { "Content-Type": "application/json", "Cache-Control": "no-cache" });
      response.end(JSON.stringify({ error: { message: "not found", type: "invalid_request_error" } }));
      return;
    }
    let body: Json;
    try {
      body = await readJson(request);
    } catch (error) {
      response.writeHead(400, { "Content-Type": "application/json", "Cache-Control": "no-cache" });
      response.end(
        JSON.stringify({
          error: {
            message: error instanceof Error ? error.message : "invalid JSON body",
            type: "invalid_request_error",
          },
        }),
      );
      return;
    }
    const model = typeof body.model === "string" && body.model.length > 0 ? body.model : defaultModel;
    const stream = body.stream === true;
    let route = "messages";
    if (path === "/v1/chat/completions") route = "chat-completions";
    else if (path === "/v1/responses") route = "responses";
    console.log(`LOOPBACK_REQUEST method=POST route=${route} stream=${String(stream)}`);
    if (stream) {
      const frames =
        route === "chat-completions"
          ? chatFrames(model)
          : route === "responses"
            ? responsesFrames(model)
            : messagesFrames(model);
      response.writeHead(200, {
        "Content-Type": "text/event-stream",
        "Cache-Control": "no-cache",
        Connection: "close",
      });
      for (const frame of frames) response.write(frame);
      response.end();
      return;
    }
    const payload =
      route === "chat-completions"
        ? chatJson(model)
        : route === "responses"
          ? responseJson(model, "completed")
          : messageJson(model, "end_turn");
    response.writeHead(200, { "Content-Type": "application/json", "Cache-Control": "no-cache" });
    response.end(JSON.stringify(payload));
  } catch (error) {
    if (!response.headersSent) {
      response.writeHead(500, { "Content-Type": "application/json", "Cache-Control": "no-cache" });
      response.end(
        JSON.stringify({
          error: {
            message: error instanceof Error ? error.message : "internal error",
            type: "internal_error",
          },
        }),
      );
    } else if (!response.writableEnded) {
      response.end();
    }
  }
});

server.on("error", (error) => {
  console.error(`LOOPBACK_ERROR ${error.message}`);
  process.exit(1);
});

server.listen(port, host, () => {
  const address = server.address();
  actualPort = typeof address === "object" && address !== null ? address.port : port;
  console.log(`LOOPBACK_READY http://${host}:${actualPort}/v1 model=${defaultModel}`);
});

for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.on(signal, () => {
    server.closeAllConnections();
    server.close(() => process.exit(0));
  });
}
