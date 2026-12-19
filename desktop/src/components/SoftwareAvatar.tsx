import { useEffect, useState } from "react";
import { request } from "@/lib/api";

const cache = new Map<string, { expires: number; result: Promise<string | null> }>();

function avatar(owner: string) {
  const now = Date.now();
  const hit = cache.get(owner);
  if (hit && hit.expires > now) return hit.result;
  const result = request<{ dataUrl: string | null }>("ownerAvatar", { owner })
    .then(({ dataUrl }) => dataUrl)
    .catch(() => null);
  cache.set(owner, { expires: now + 600_000, result });
  if (cache.size > 256) cache.delete(cache.keys().next().value!);
  return result;
}

function OwnerImage({ owner }: { owner: string }) {
  const [src, setSrc] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    let active = true;
    avatar(owner).then((url) => {
      if (active) setSrc(url);
    });
    return () => {
      active = false;
    };
  }, [owner]);
  return src ? (
    <img
      src={src}
      alt=""
      className={loaded ? "loaded" : ""}
      onLoad={() => setLoaded(true)}
      onError={() => setSrc(null)}
    />
  ) : null;
}

export function SoftwareAvatar({ repository, update }: { repository: string; update?: boolean }) {
  const key = repository.toLowerCase();
  const [owner, repo] = key.split("/");
  const initials = (repo || owner)
    .split(/[-_. ]+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((word) => word[0])
    .join("")
    .toUpperCase();
  let hash = 0;
  for (const char of key) hash = (hash * 31 + char.charCodeAt(0)) | 0;
  return (
    <span
      className="sw-avatar"
      data-tone={hash & 7}
      data-update={update || undefined}
      aria-hidden="true"
    >
      {initials}
      <OwnerImage key={owner} owner={owner} />
    </span>
  );
}
