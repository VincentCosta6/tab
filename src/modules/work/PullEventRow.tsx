import { useContext, useState } from "react";
import { Icon } from "../../design/icons";
import { timeAgo } from "../../lib/format";
import { useLinkPreview } from "../../lib/linkPreview";
import { openLink } from "../../lib/links";
import type { PullEvent } from "./chatResults";
import { ChatReview, PullChanges } from "./PullChanges";

const actions = { mentioned: "Mentioned", created: "Opened", linked: "Linked", autofix: "Sent to Autofix" };

// The timestamp describes the event. The status always describes the PR now.
export function PullEventRow({ event, onJump }: { event: PullEvent; onJump?: () => void }) {
  const { pull, at, action } = event;
  const { sum } = useLinkPreview(pull.url);
  const [show, setShow] = useState(false);
  const review = useContext(ChatReview);
  const name = `${pull.repo} #${pull.number}`;
  const label = actions[action];
  const title = [label, name, sum?.title, sum?.status && `Now · ${sum.status.label}`, new Date(at).toLocaleString()].filter(Boolean).join(" · ");
  return <div className="pull-event" data-pull-message={event.message} data-pull-url={pull.url}>
    <button className="pull-event-link" title={title} aria-label={`View diff · ${title}`}
      onClick={e => {
        if (e.metaKey || e.ctrlKey || e.shiftKey) void openLink(pull.url, e);
        else if (review) review(pull);
        else setShow(true);
      }}>
      <Icon name={action === "autofix" ? "zap" : "git-pull-request"} size={14} />
      <span>{label}</span>
      <strong>{name}</strong>
      {sum?.status && <span className={`pull-signal tone-${sum.status.tone}`}>{sum.status.label}</span>}
    </button>
    <time dateTime={at} title={new Date(at).toLocaleString()}>{timeAgo(at)}</time>
    {onJump && <button className="pull-event-jump" aria-label={`Show ${name} in chat`} onClick={onJump}>
      <Icon name="message" size={12} /> Show in chat
    </button>}
    {show && <PullChanges pull={pull} onBack={() => setShow(false)} />}
  </div>;
}
