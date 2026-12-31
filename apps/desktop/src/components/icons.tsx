// Dandipost's icons: Solar Linear by 480 Design (CC BY 4.0, credited in NOTICE),
// drawn with a 2px stroke. Outline only, never the filled styles. Every screen
// imports icons from here, so the stroke and default size are set in one place.
// Pass size, strokeWidth or className to override per use.
import { forwardRef, type SVGProps } from "react";
import { solar } from "./solar";

export type IconProps = Omit<SVGProps<SVGSVGElement>, "ref" | "children" | "dangerouslySetInnerHTML"> & { size?: number };
export type Icon = ReturnType<typeof make>;

function make(name: string, body: string) {
  const C = forwardRef<SVGSVGElement, IconProps>(({ size = 20, ...props }, ref) => (
    <svg
      ref={ref}
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      strokeWidth={2}
      {...props}
      dangerouslySetInnerHTML={{ __html: body }}
    />
  ));
  C.displayName = name;
  return C;
}

export const Add01Icon = make("Add01Icon", solar["add-linear"]);
export const Alert02Icon = make("Alert02Icon", solar["danger-triangle-linear"]);
export const AlertCircleIcon = make("AlertCircleIcon", solar["danger-circle-linear"]);
export const ArrowDown01Icon = make("ArrowDown01Icon", solar["alt-arrow-down-linear"]);
export const ArrowDown02Icon = make("ArrowDown02Icon", solar["arrow-down-linear"]);
export const ArrowDownRight01Icon = make("ArrowDownRight01Icon", solar["arrow-right-down-linear"]);
export const ArrowLeft01Icon = make("ArrowLeft01Icon", solar["alt-arrow-left-linear"]);
export const ArrowRight01Icon = make("ArrowRight01Icon", solar["alt-arrow-right-linear"]);
export const ArrowUp02Icon = make("ArrowUp02Icon", solar["arrow-up-linear"]);
export const ArrowUpRight01Icon = make("ArrowUpRight01Icon", solar["arrow-right-up-linear"]);
export const AtIcon = make("AtIcon", solar["mention-circle-linear"]);
export const Attachment01Icon = make("Attachment01Icon", solar["paperclip-linear"]);
export const Bookmark02Icon = make("Bookmark02Icon", solar["bookmark-linear"]);
export const BubbleIcon = make("BubbleIcon", solar["chat-round-linear"]);
export const BubbleChatIcon = make("BubbleChatIcon", solar["chat-round-dots-linear"]);
export const Calendar03Icon = make("Calendar03Icon", solar["calendar-linear"]);
export const CalendarClockIcon = make("CalendarClockIcon", solar["calendar-mark-linear"]);
export const Cancel01Icon = make("Cancel01Icon", solar["close-linear"]);
export const ChartColumnIcon = make("ChartColumnIcon", solar["chart-2-linear"]);
export const ChartLineData01Icon = make("ChartLineData01Icon", solar["graph-up-linear"]);
export const Clock01Icon = make("Clock01Icon", solar["clock-circle-linear"]);
export const CloudIcon = make("CloudIcon", solar["cloud-linear"]);
export const Comment01Icon = make("Comment01Icon", solar["chat-square-line-linear"]);
export const ComputerTerminal01Icon = make("ComputerTerminal01Icon", solar["programming-linear"]);
export const Copy01Icon = make("Copy01Icon", solar["copy-linear"]);
export const CpuIcon = make("CpuIcon", solar["cpu-linear"]);
export const Cursor01Icon = make("Cursor01Icon", solar["cursor-linear"]);
export const Delete02Icon = make("Delete02Icon", solar["trash-bin-trash-linear"]);
export const FavouriteIcon = make("FavouriteIcon", solar["heart-linear"]);
export const GitMergeIcon = make("GitMergeIcon", solar["git-merge-linear"]);
export const Globe02Icon = make("Globe02Icon", solar["global-linear"]);
export const Heading02Icon = make("Heading02Icon", solar["text-heading-linear"]);
export const Image01Icon = make("Image01Icon", solar["gallery-linear"]);
export const ImageAdd01Icon = make("ImageAdd01Icon", solar["gallery-plus-linear"]);
export const ImageNotFound01Icon = make("ImageNotFound01Icon", solar["gallery-off-linear"]);
export const InformationCircleIcon = make("InformationCircleIcon", solar["info-circle-linear"]);
export const Key01Icon = make("Key01Icon", solar["key-linear"]);
export const LaptopIcon = make("LaptopIcon", solar["laptop-linear"]);
export const Layers01Icon = make("Layers01Icon", solar["layers-linear"]);
export const LeftToRightListBulletIcon = make("LeftToRightListBulletIcon", solar["list-unordered-linear"]);
export const LeftToRightListNumberIcon = make("LeftToRightListNumberIcon", solar["list-ordered-linear"]);
export const Link01Icon = make("Link01Icon", solar["link-linear"]);
export const LinkSquare02Icon = make("LinkSquare02Icon", solar["square-arrow-right-up-linear"]);
export const Loading03Icon = make("Loading03Icon", solar["loader-linear"]);
export const Mail01Icon = make("Mail01Icon", solar["letter-linear"]);
export const MagicWand01Icon = make("MagicWand01Icon", solar["magic-wand-3-linear"]);
export const MoonIcon = make("MoonIcon", solar["moon-linear"]);
export const MoreHorizontalIcon = make("MoreHorizontalIcon", solar["menu-dots-linear"]);
export const MusicNote01Icon = make("MusicNote01Icon", solar["music-note-linear"]);
export const Notification02Icon = make("Notification02Icon", solar["bell-linear"]);
export const PencilEdit01Icon = make("PencilEdit01Icon", solar["pen-linear"]);
export const PencilEdit02Icon = make("PencilEdit02Icon", solar["pen-new-square-linear"]);
export const PlayIcon = make("PlayIcon", solar["play-linear"]);
export const RefreshIcon = make("RefreshIcon", solar["refresh-linear"]);
export const RepeatIcon = make("RepeatIcon", solar["repeat-linear"]);
export const RssIcon = make("RssIcon", solar["rss-linear"]);
export const Search01Icon = make("Search01Icon", solar["magnifier-linear"]);
export const SentIcon = make("SentIcon", solar["plane-2-linear"]);
export const Settings02Icon = make("Settings02Icon", solar["settings-linear"]);
export const Share01Icon = make("Share01Icon", solar["forward-right-linear"]);
export const Share08Icon = make("Share08Icon", solar["upload-minimalistic-linear"]);
export const Shield01Icon = make("Shield01Icon", solar["shield-check-linear"]);
export const SlidersHorizontalIcon = make("SlidersHorizontalIcon", solar["tuning-2-linear"]);
export const SmileIcon = make("SmileIcon", solar["smile-circle-linear"]);
export const SparklesIcon = make("SparklesIcon", solar["sparkles-linear"]);
export const SquareIcon = make("SquareIcon", solar["stop-linear"]);
export const SquareLock02Icon = make("SquareLock02Icon", solar["lock-keyhole-linear"]);
export const Tag01Icon = make("Tag01Icon", solar["tag-linear"]);
export const TextBoldIcon = make("TextBoldIcon", solar["text-bold-linear"]);
export const TextUnderlineIcon = make("TextUnderlineIcon", solar["text-underline-linear"]);
export const ThumbsUpIcon = make("ThumbsUpIcon", solar["like-linear"]);
export const Tick02Icon = make("Tick02Icon", solar["check-linear"]);
export const Upload04Icon = make("Upload04Icon", solar["upload-linear"]);
export const UserGroupIcon = make("UserGroupIcon", solar["users-group-rounded-linear"]);
export const Video01Icon = make("Video01Icon", solar["videocamera-record-linear"]);
export const ViewIcon = make("ViewIcon", solar["eye-linear"]);
export const ViewOffSlashIcon = make("ViewOffSlashIcon", solar["eye-off-linear"]);
export const WebhookIcon = make("WebhookIcon", solar["workflow-linear"]);
