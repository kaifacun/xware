// 에이전트에 MCP 를 등록하는 명령을 만든다. 사용자가 **복사해 붙이는 유일한 길**이므로 경로의 빈칸을 반드시 감싼다.
// 이 앱은 macOS 에서만 돈다(VMware Fusion 이 macOS 전용이다) — 그래서 POSIX 인용 하나면 된다.

/** POSIX 셸의 한 낱말로 감싼다 */
export function shellQuote(text: string): string {
  if (/^[A-Za-z0-9_/.:=@%+-]+$/.test(text)) return text;
  return `'${text.replace(/'/g, `'\\''`)}'`;
}

export interface Registration {
  claudeCode: string;
  codex: string;
  /** mcp.json 류에 넣는 모양 */
  json: string;
}

export function registrationCommands(nodePath: string, mcpPath: string): Registration {
  const tail = `${shellQuote(nodePath)} ${shellQuote(mcpPath)}`;
  return {
    claudeCode: `claude mcp add xware -s user -- ${tail}`,
    codex: `codex mcp add xware -- ${tail}`,
    json: JSON.stringify({ xware: { command: nodePath, args: [mcpPath] } }, null, 2),
  };
}
