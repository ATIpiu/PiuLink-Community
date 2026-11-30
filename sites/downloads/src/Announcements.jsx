import { useEffect, useState } from "react";

const feed = import.meta.env.DEV
  ? import.meta.env.BASE_URL + "announcements.json"
  : "https://atipiu.github.io/PiuLink-Community/announcements.json";

export function Announcements() {
  const [items, setItems] = useState([]);
  useEffect(() => {
    const request = new AbortController();
    const timeout = setTimeout(() => request.abort(), 5000);
    fetch(feed, { cache: "no-cache", credentials: "omit", redirect: "error", signal: request.signal })
      .then(response => {
        if (!response.ok) throw new Error("Announcement feed unavailable");
        return response.arrayBuffer();
      })
      .then(bytes => {
        if (bytes.byteLength > 16384) return;
        const data = JSON.parse(new TextDecoder().decode(bytes));
        if (data?.version !== 1 || !Array.isArray(data.items)) return;
        setItems(data.items.slice(0, 3).filter(item =>
          typeof item?.title === "string" && item.title.trim() && item.title.length <= 100 &&
          typeof item.body === "string" && item.body.trim() && item.body.length <= 600
        ));
      })
      .catch(() => {})
      .finally(() => clearTimeout(timeout));
    return () => {
      clearTimeout(timeout);
      request.abort();
    };
  }, []);
  if (items.length === 0) return null;
  return (
    <aside className="wrap site-announcements" aria-labelledby="announcements-title" aria-live="polite">
      <div className="announcement-card">
        <h2 id="announcements-title">公告</h2>
        <ul>
          {items.map(({ title, body }, index) => (
            <li key={index}><h3>{title}</h3><p>{body}</p></li>
          ))}
        </ul>
      </div>
    </aside>
  );
}
