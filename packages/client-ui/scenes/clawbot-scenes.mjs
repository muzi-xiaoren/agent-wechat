// WeChat ClawBot (@weclaw) chat view on desktop and mobile viewports.
import { ACCOUNT } from "./accounts.mjs";
import { row, standardWorld } from "./shared.mjs";

const CLAWBOT_ID = "sim_clawbot@weclaw";
const CLAWBOT_NAME = "ClawBot Helper";
const QUESTION_TEXT = "Can you summarize the weekend trail checklist?";
const ANSWER_EXCERPT = "Here is a short checklist: water, shell jacket, headlamp";

/** Standard chats plus one synthetic ClawBot conversation. */
async function clawbotWorld(sim) {
  const world = await standardWorld(sim);
  await sim.seedClawBot();
  await sim.warmAvatars([CLAWBOT_ID], ["CH"]);
  return { ...world, clawbot: CLAWBOT_ID };
}

/** Assert the ClawBot chat keeps its contact name across every surface (header, sender, composer, list). */
async function expectClawBotName({ page, expect }) {
  await expect(page.locator(".chat-header")).toContainText(CLAWBOT_NAME);
  await expect(page.locator(".chat-header")).not.toContainText("Alex Morgan");
  await expect(page.locator(".messages .message-meta b")).toHaveText(CLAWBOT_NAME);
  await expect(page.locator(".composer textarea")).toHaveAttribute("placeholder", new RegExp(CLAWBOT_NAME));
  if ((page.viewportSize()?.width ?? 1280) > 720) {
    const clawbotRow = row(page, CLAWBOT_NAME);
    await expect(clawbotRow).toBeVisible();
    await expect(clawbotRow).toContainText("Here is a short checklist");
    await expect(row(page, "Alex Morgan")).toHaveCount(0);
  }
}

export const clawbotScenes = [
  {
    name: "clawbot-chat",
    route: "chat",
    description: "WeChat ClawBot chat showing a plain-text exchange with unsupported call and composer actions hidden.",
    viewports: ["desktop", "narrow"],
    setup: clawbotWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.clawbot }),
    ready: async ({ page, expect }) => {
      await expectClawBotName({ page, expect });
      await expect(page.locator(".messages").getByText(QUESTION_TEXT)).toBeVisible();
      await expect(page.locator(".messages").getByText(ANSWER_EXCERPT)).toBeVisible();
      await expect(page.getByRole("button", { name: "Attach file" })).toBeVisible();
      // Unsupported actions are hidden rather than explained.
      await expect(page.getByRole("button", { name: "Stickers" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Share contact card" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Send location" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Voice call" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Video call" })).toHaveCount(0);
    },
    verify: async ({ page, expect }) => {
      await expectClawBotName({ page, expect });
    },
  },
];
