import onboarding from "./onboarding.mjs";
import projects from "./projects.mjs";
import timeline from "./timeline.mjs";
import agent from "./agent.mjs";
import plan from "./plan.mjs";
import undo from "./undo.mjs";
import assistant from "./assistant.mjs";
import playback from "./playback.mjs";
import clips from "./clips.mjs";
import claude from "./claude.mjs";
import claudeMore from "./claude-more.mjs";
import demos from "./demos.mjs";
import promo from "./promo.mjs";
import mcp from "./mcp.mjs";
import alac from "./alac.mjs";
import rcChat from "./rc-chat.mjs";
import rcSwitch from "./rc-switch.mjs";

// 10-mcp-open needs the project terminal/take.sh prepares, so it runs only when MCP_PROJECT names one.
const mcpStories = process.env.MCP_PROJECT ? mcp : [];

export const stories = [...onboarding, ...projects, ...timeline, ...agent, ...plan, ...undo, ...assistant, ...playback, ...clips, ...claude, ...claudeMore, ...demos, ...promo, ...mcpStories, ...alac, ...(process.env.RC_CHAT ? [...rcChat, ...rcSwitch] : [])];
