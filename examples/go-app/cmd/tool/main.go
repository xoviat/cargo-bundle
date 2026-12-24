// The non-GUI Go tool: it ships without a launcher and keeps the console
// subsystem even when the bundle targets Windows.
package main

import "fmt"

func main() {
	fmt.Println("hello from the Go tool")
}
