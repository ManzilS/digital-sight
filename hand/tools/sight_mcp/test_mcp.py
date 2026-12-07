import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from server import SightMcpServer


class TestSightMcp(unittest.TestCase):
    def test_initialize_and_list_tools(self):
        srv = SightMcpServer()
        init = srv.handle_message({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        self.assertEqual(init["result"]["serverInfo"]["name"], "sight-mcp")

        listed = srv.handle_message({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        names = [t["name"] for t in listed["result"]["tools"]]
        self.assertEqual(names, ["hand_health", "observe_screen", "query_element", "act"])

    def test_act_without_observation_returns_error(self):
        srv = SightMcpServer()
        resp = srv.handle_message({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "act", "arguments": {"do": "click", "element": 1}},
        })
        self.assertTrue(resp["result"]["isError"])
        self.assertIn("not found", resp["result"]["content"][0]["text"])


if __name__ == "__main__":
    unittest.main()
