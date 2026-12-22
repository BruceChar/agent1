import { createDeepSeekClient } from "@agent-one/providers";

async function main() {
    console.log("hello Agent One");
    const reasoner = createDeepSeekClient();

    while (true) {}
}

main();
