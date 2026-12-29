import React, { useCallback, useEffect, useRef, useState } from "react";
import { Icon } from "./Icons.jsx";
import { repository } from "./catalog.js";

const PRIMARY_FEED =
  typeof location !== "undefined" && location.hostname === "blog.atipiu.org"
    ? "/piulink/v1/tickets"
    : "https://blog.atipiu.org/piulink/v1/tickets";

const FALLBACK_FEED = "https://piulink.atipiu.org:8443/piulink/v1/tickets";
const FEED_TIMEOUT_MS = 6000;
const ALLOWED_ISSUE_PREFIX = "https://github.com/ATIpiu/PiuLink-Community/issues/";

const TYPE_META = {
  bug: { label: "Bug", cls: "ticket-badge is-bug" },
  feature_request: { label: "功能建议", cls: "ticket-badge is-feature" },
  escalate_human: { label: "待排查", cls: "ticket-badge is-triage" },
};

const STATUS_LABEL = {
  open: "待处理",
  submitted: "已登记",
  resolved: "已解决",
  closed: "已关闭",
};

function formatTime(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function asTrimmedString(value) {
  return typeof value === "string" ? value.trim() : "";
}

function normalizeTicketItem(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return null;
  }
  const id =
    typeof raw.id === "number" && Number.isSafeInteger(raw.id) && raw.id > 0
      ? raw.id
      : null;
  const title = asTrimmedString(raw.title);
  if (id === null || !title) {
    return null;
  }
  const rawType = asTrimmedString(raw.ticket_type);
  const rawStatus = asTrimmedString(raw.status);
  const rawIssueUrl = asTrimmedString(raw.github_issue_url);
  const githubIssueUrl =
    rawIssueUrl.startsWith(ALLOWED_ISSUE_PREFIX) &&
    /^[1-9][0-9]{0,9}$/.test(rawIssueUrl.slice(ALLOWED_ISSUE_PREFIX.length))
      ? rawIssueUrl
      : "";

  return {
    id,
    ticket_type: Object.prototype.hasOwnProperty.call(TYPE_META, rawType)
      ? rawType
      : "bug",
    title,
    summary: asTrimmedString(raw.summary),
    root_cause: asTrimmedString(raw.root_cause),
    resolution: asTrimmedString(raw.resolution),
    evidence: asTrimmedString(raw.evidence),
    log_receipt_id: asTrimmedString(raw.log_receipt_id),
    status: Object.prototype.hasOwnProperty.call(STATUS_LABEL, rawStatus)
      ? rawStatus
      : "submitted",
    created_at: asTrimmedString(raw.created_at),
    updated_at: asTrimmedString(raw.updated_at),
    github_issue_url: githubIssueUrl,
  };
}

async function fetchFeed(url, signal) {
  const resp = await fetch(url, {
    cache: "no-cache",
    credentials: "omit",
    signal,
  });
  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status}`);
  }
  const bytes = await resp.arrayBuffer();
  if (bytes.byteLength > 65536) {
    throw new Error("Ticket feed too large");
  }
  const data = JSON.parse(new TextDecoder().decode(bytes));
  if (data?.version !== 1 || !Array.isArray(data.items)) {
    throw new Error("Invalid ticket feed");
  }
  const rawItems = data.items.slice(0, 10);
  const items = [];
  const seenIds = new Set();
  let malformedCount = 0;
  for (const entry of rawItems) {
    const normalized = normalizeTicketItem(entry);
    if (!normalized) {
      malformedCount += 1;
      continue;
    }
    if (seenIds.has(normalized.id)) {
      continue;
    }
    seenIds.add(normalized.id);
    items.push(normalized);
  }
  if (rawItems.length > 0 && items.length === 0) {
    throw new Error("All ticket items malformed");
  }
  return {
    limit:
      typeof data.limit === "number" &&
      Number.isFinite(data.limit) &&
      data.limit > 0
        ? data.limit
        : 10,
    updatedAt: asTrimmedString(data.updated_at),
    items,
    malformedCount,
  };
}

async function fetchFeedWithTimeout(url, parentSignal, timeoutMs = FEED_TIMEOUT_MS) {
  if (parentSignal?.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
  const attemptController = new AbortController();
  const onParentAbort = () => attemptController.abort(parentSignal.reason);
  if (parentSignal) {
    parentSignal.addEventListener("abort", onParentAbort, { once: true });
  }
  const timer = setTimeout(() => {
    attemptController.abort(new DOMException("Timeout", "TimeoutError"));
  }, timeoutMs);
  try {
    return await fetchFeed(url, attemptController.signal);
  } finally {
    clearTimeout(timer);
    if (parentSignal) {
      parentSignal.removeEventListener("abort", onParentAbort);
    }
  }
}

export function Tickets() {
  const [state, setState] = useState({
    loading: true,
    error: false,
    limit: 10,
    updatedAt: "",
    items: [],
    malformedCount: 0,
  });

  const abortRef = useRef(null);
  const requestIdRef = useRef(0);

  const load = useCallback(() => {
    if (abortRef.current) {
      abortRef.current.abort();
    }
    const controller = new AbortController();
    abortRef.current = controller;
    const requestId = ++requestIdRef.current;

    setState((prev) => ({ ...prev, loading: true, error: false }));

    const run = async () => {
      try {
        return await fetchFeedWithTimeout(PRIMARY_FEED, controller.signal);
      } catch (primaryErr) {
        if (controller.signal.aborted || PRIMARY_FEED === FALLBACK_FEED) {
          throw primaryErr;
        }
        return await fetchFeedWithTimeout(FALLBACK_FEED, controller.signal);
      }
    };

    run()
      .then((feed) => {
        if (requestId !== requestIdRef.current) return;
        setState({
          loading: false,
          error: false,
          limit: feed.limit,
          updatedAt: feed.updatedAt,
          items: feed.items,
          malformedCount: feed.malformedCount,
        });
      })
      .catch(() => {
        if (requestId !== requestIdRef.current || controller.signal.aborted) {
          return;
        }
        setState((prev) => ({ ...prev, loading: false, error: true }));
      });
  }, []);

  useEffect(() => {
    load();
    return () => {
      requestIdRef.current += 1;
      if (abortRef.current) {
        abortRef.current.abort();
        abortRef.current = null;
      }
    };
  }, [load]);

  const updatedAtText = formatTime(state.updatedAt);

  return (
    <section id="tickets" className="wrap tickets" aria-labelledby="tickets-title">
      <div className="tickets-heading">
        <div>
          <h2 id="tickets-title">工单动态</h2>
          <p className="tickets-sub">
            由 QQ 官方智能客服实时同步并自动脱敏，官网仅保留最新 {state.limit} 条公开工单。
          </p>
        </div>
        <div className="tickets-actions">
          <button
            type="button"
            className="tickets-refresh"
            disabled={state.loading}
            onClick={load}
          >
            {state.loading ? "刷新中…" : "刷新"}
          </button>
          <a href={repository + "/issues/new/choose"}>
            提交新反馈 <Icon name="external" size={14} />
          </a>
        </div>
      </div>

      {state.error && state.items.length > 0 && (
        <div
          className="tickets-banner is-stale"
          role="status"
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "8px 12px",
            marginBottom: "14px",
            padding: "10px 14px",
            borderRadius: "10px",
            border: "1px solid rgba(217, 119, 6, 0.35)",
            background: "rgba(217, 119, 6, 0.08)",
            fontSize: "0.9rem",
          }}
        >
          <span>
            刷新失败，当前显示上次成功加载的缓存内容
            {updatedAtText ? `（上次更新：${updatedAtText}）` : ""}。
          </span>
          <button
            type="button"
            className="tickets-refresh"
            disabled={state.loading}
            onClick={load}
          >
            重试
          </button>
        </div>
      )}

      {state.malformedCount > 0 && (
        <div
          className="tickets-banner is-warning"
          role="status"
          style={{
            marginBottom: "14px",
            padding: "10px 14px",
            borderRadius: "10px",
            border: "1px solid rgba(180, 83, 9, 0.3)",
            background: "rgba(180, 83, 9, 0.06)",
            fontSize: "0.875rem",
          }}
        >
          部分工单数据格式异常，已自动忽略 {state.malformedCount} 条异常记录。
        </div>
      )}

      {state.loading && state.items.length === 0 ? (
        <p className="tickets-empty">正在加载最新工单…</p>
      ) : state.error && state.items.length === 0 ? (
        <p className="tickets-empty">
          工单服务暂不可达，您仍可前往{" "}
          <a href={repository + "/issues"}>GitHub Issues</a> 查看或提交反馈。
        </p>
      ) : state.items.length === 0 ? (
        <p className="tickets-empty">暂无公开工单记录。</p>
      ) : (
        <ol className="tickets-list">
          {state.items.map((item) => {
            const typeMeta = TYPE_META[item.ticket_type] || TYPE_META.bug;
            const statusText = STATUS_LABEL[item.status] || "已登记";
            const timeText = formatTime(item.updated_at || item.created_at);
            const hasDetails = Boolean(
              item.root_cause ||
                item.resolution ||
                item.evidence ||
                item.log_receipt_id ||
                item.github_issue_url
            );
            return (
              <li className="ticket-card" key={item.id}>
                <div className="ticket-meta">
                  <span className="ticket-id">#{item.id}</span>
                  <span className={typeMeta.cls}>{typeMeta.label}</span>
                  <span className="ticket-status">{statusText}</span>
                  {timeText && <time className="ticket-time">{timeText}</time>}
                </div>
                <h3 className="ticket-title">{item.title}</h3>
                {item.summary && item.summary !== item.title && (
                  <p className="ticket-summary">{item.summary}</p>
                )}
                {hasDetails && (
                  <details className="ticket-details">
                    <summary>查看排查详情</summary>
                    <div className="ticket-details-body">
                      {item.root_cause && (
                        <div>
                          <strong>初步根因</strong>
                          <p>{item.root_cause}</p>
                        </div>
                      )}
                      {item.resolution && (
                        <div>
                          <strong>当前建议 / 处理</strong>
                          <p>{item.resolution}</p>
                        </div>
                      )}
                      {item.evidence && (
                        <div>
                          <strong>排查证据摘要</strong>
                          <p>{item.evidence}</p>
                        </div>
                      )}
                      <div className="ticket-footnotes">
                        {item.log_receipt_id && (
                          <span>诊断回执：<code>{item.log_receipt_id}</code></span>
                        )}
                        {item.github_issue_url && (
                          <a href={item.github_issue_url}>
                            关联 GitHub Issue <Icon name="external" size={12} />
                          </a>
                        )}
                      </div>
                    </div>
                  </details>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}
