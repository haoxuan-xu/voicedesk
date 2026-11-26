import { HugeiconsIcon } from "@hugeicons/react";
import { AudioWave01Icon } from "@hugeicons/core-free-icons";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";

export function BrandMark() {
  return (
    <Avatar className="brand-mark rounded-[15px] after:hidden">
      <AvatarFallback className="rounded-[15px] bg-transparent text-white">
        <HugeiconsIcon icon={AudioWave01Icon} strokeWidth={2.2} className="size-5" />
      </AvatarFallback>
    </Avatar>
  );
}
