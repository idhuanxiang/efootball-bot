import type { BotModule } from "../../api";
import type { LeftId } from "./helpers";

// Module labels remain available while the host is connecting.
export const FALLBACK_MODULES: BotModule[] = [
  {
    id: "intl",
    display_name: "我的联赛",
    summary: "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
    handoff_eligible: true,
  },
  {
    id: "intlweekly",
    display_name: "每周活动",
    summary: "每周活动：活动列表/介绍页/挑战清单/阵容挑战/赛后活动地图",
    handoff_eligible: false,
  },
  {
    id: "intlladder",
    display_name: "AI排位",
    summary: "AI排位：组别主页→比赛循环",
    handoff_eligible: true,
  },
  {
    id: "intlstudbuy",
    display_name: "胚子购买",
    summary: "胚子购买：合同页筛选/购买/到手确认",
    handoff_eligible: false,
  },
  {
    id: "intlstudtrain",
    display_name: "技巧工坊",
    summary: "技巧工坊：筛选 + 技巧训练",
    handoff_eligible: true,
  },
  {
    id: "intlstud",
    display_name: "技巧买+训",
    summary: "技巧买+训：先购买 0GP 胚子，再自动筛选并技巧培训",
    handoff_eligible: true,
  },
];

export const START_CONFIRMED_KEY = "efootball-bot.start-confirmed";
export const RAIL_WIDTH_KEY = "efootball-bot.rail-width";

export const LEFT_ITEMS: { id: LeftId; name: string; icon: string }[] = [
  { id: "prematch", name: "赛前快捷设置", icon: "sliders" },
  { id: "task-queue", name: "任务顺序", icon: "arrows-right-left" },
  { id: "intl", name: "我的联赛", icon: "trophy" },
  { id: "intlweekly", name: "每周活动", icon: "calendar" },
  { id: "intlladder", name: "AI排位", icon: "trend" },
  { id: "stud", name: "技巧工坊", icon: "user" },
];

export const MODULE_META: Record<string, { title: string; desc: string }> = {
  intl: {
    title: "我的联赛",
    desc: "按设定难度进行比赛。可在高级设置中选择赛前加成和满级换人。",
  },
  intlweekly: {
    title: "每周活动",
    desc: "核对主要奖励和下一档积分奖励，完成后切换到下一个活动。",
  },
  intlladder: {
    title: "AI排位",
    desc: "对阵 AI，达到场次、组别或评分目标后停止。",
  },
  intlstudbuy: {
    title: "技巧工坊",
    desc: "单独开启执行对应环节，同时开启自动先买后训。",
  },
  intlstudtrain: {
    title: "技巧工坊",
    desc: "单独开启执行对应环节，同时开启自动先买后训。",
  },
  intlstud: {
    title: "技巧工坊",
    desc: "单独开启执行对应环节，同时开启自动先买后训。",
  },
};
