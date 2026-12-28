import React, { useCallback, useEffect, useState } from "react";
import { Icon } from "./Icons.jsx";
import { repository } from "./catalog.js";

const PRIMARY_FEED =
  typeof location !== "undefined" && location.hostname === "blog.atipiu.org"
    ? "/piulink/v1/tickets"
    : "https://blog.atipiu.org/piulink/v1/tickets";

const FALLBACK_FEED = "https://piulink.atipiu.org:8443/piulink/v1/tickets";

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
  return {
    limit: typeof data.limit === "number" ? data.limit : 10,
    updatedAt: typeof data.updated_at === "string" ? data.updated_at : "",
    items: data.items.slice(0, 10),
  };
}

export function Tickets() {
  const [state, setState] = useState({
    loading: true,
    error: false,
    limit: 10,
    updatedAt: "",
    items: [],
  });

  const load = useCallback(() => {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 6000);
    setState((prev) => ({ ...prev, loading: true, error: false }));

    fetchFeed(PRIMARY_FEED, controller.signal)
      .catch(() => {
        if (PRIMARY_FEED === FALLBACK_FEED) throw new Error("unavailable");
        return fetchFeed(FALLBACK_FEED, controller.signal);
      })
      .then((feed) => {
        setState({
          loading: false,
          error: false,
          limit: feed.limit,
          updatedAt: feed.updatedAt,
          items: feed.items,
        });
      })
      .catch(() => {
        setState((prev) => ({ ...prev, loading: false, error: true }));
      })
      .finally(() => clearTimeout(timeout));

    return () => {
      clearTimeout(timeout);
      controller.abort();
    };
  }, []);

  useEffect(() => load(), [load]);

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
