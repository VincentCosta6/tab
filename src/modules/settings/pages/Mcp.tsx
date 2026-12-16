import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Button, Card, FormRow, Section } from "../../../design/components";
import { api } from "../../../lib/api";

export function McpPage() {
  const mcp = useQuery({ queryKey: ["mcp"], queryFn: api.mcpInfo });
  const [copied, setCopied] = useState("");
  const copy = async (key: "url" | "token") => {
    const value = mcp.data?.[key];
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
      setCopied(key);
    } catch { setCopied("error"); }
  };
  return <>
    <Section title="Tab sessions" description="Agents you start here connect automatically.">
      <Card>
        <FormRow label="Results"><span>Show files, previews, pull requests and questions in chat.</span></FormRow>
        <FormRow label="Threads"><span>Register a follow-up, start it now or later, and check its status.</span></FormRow>
        <FormRow label="Project context"><span>Only the project coordinator can search its threads. Search includes user and assistant messages, with semantic matches when enabled.</span></FormRow>
        <FormRow label="Preferences"><span>Changes to chat view, reply length and suggestions need your approval.</span></FormRow>
      </Card>
    </Section>
    <Section title="External clients" description="Use the local URL and bearer token to connect a trusted MCP client to your queue. Keep the token private.">
      <Card>
        <FormRow label="Server URL" help={mcp.data?.url ?? (mcp.isPending ? "Checking…" : "Offline")}>
          <Button size="sm" icon="copy" disabled={!mcp.data?.url} onClick={() => void copy("url")}>{copied === "url" ? "Copied" : "Copy URL"}</Button>
        </FormRow>
        <FormRow label="Bearer token">
          <Button size="sm" icon="copy" disabled={!mcp.data?.token} onClick={() => void copy("token")}>{copied === "token" ? "Copied" : "Copy token"}</Button>
        </FormRow>
        {copied === "error" && <p role="alert">Couldn’t access the clipboard.</p>}
      </Card>
    </Section>
  </>;
}
