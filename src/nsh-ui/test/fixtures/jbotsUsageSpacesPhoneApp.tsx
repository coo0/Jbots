import "./installObpSocket";
import { installProductLinks } from "../../src/productLinks";

// Enable JBots while keeping the test connection and shell remote-only.
installProductLinks("{}");
void import("./libraryApp");
