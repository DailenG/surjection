"""MCP server that lists terminal panes."""

from mcp.server.mcpserver import MCPServer

mcp = MCPServer("panes")


@mcp.tool()
def panes_list() -> list[str]:
    """The open panes."""
    return []


def main() -> None:
    mcp.run()


if __name__ == "__main__":
    main()
