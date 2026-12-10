import { useEffect, useState } from "react";
import { steamQueueAvatar } from "../api";

const inFlight = new Map<string, Promise<string | null>>();
function readAvatar(id: string) {
  const existing = inFlight.get(id);
  if (existing) return existing;
  const request = steamQueueAvatar(id).catch(() => null);
  inFlight.set(id, request);
  void request.then(() => { if (inFlight.get(id) === request) inFlight.delete(id); });
  return request;
}

export default function SteamAccountAvatar({ id, name }: { id: string; name: string }) {
  const [image, setImage] = useState<{ id: string; url: string }>();
  useEffect(() => {
    let live = true;
    void readAvatar(id).then((url) => {
      if (live && url?.startsWith("data:image/png;base64,")) setImage({ id, url });
    });
    return () => { live = false; };
  }, [id]);

  return (
    <span aria-hidden className="grid size-9 shrink-0 place-items-center overflow-hidden rounded-xl font-semibold"
      style={{ color: "var(--accent)", background: "var(--surface-elevated)" }}>
      {image?.id === id
        ? <img alt="" draggable={false} src={image.url} className="size-full object-cover"
            onError={() => setImage(undefined)} />
        : Array.from(name)[0] ?? "S"}
    </span>
  );
}
