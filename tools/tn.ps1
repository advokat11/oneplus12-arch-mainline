# Run one shell command on the phone's busybox telnetd and print the output.
param([Parameter(Mandatory)][string]$Cmd, [int]$TimeoutSec = 60)
$c = [Net.Sockets.TcpClient]::new('172.16.42.1', 23)
$s = $c.GetStream(); $s.ReadTimeout = 1000
$enc = [Text.Encoding]::UTF8
$marker = "__DONE_$(Get-Random)__"
$sb = [Text.StringBuilder]::new()
function Read-Avail {
    $buf = New-Object byte[] 65536
    while ($s.DataAvailable) {
        $n = $s.Read($buf, 0, $buf.Length); $i = 0
        while ($i -lt $n) {
            if ($buf[$i] -eq 255) {           # telnet IAC: refuse every option
                $verb = $buf[$i + 1]; $opt = $buf[$i + 2]
                if ($verb -eq 253) { $s.Write([byte[]](255, 252, $opt), 0, 3) }      # DO -> WONT
                elseif ($verb -eq 251) { $s.Write([byte[]](255, 254, $opt), 0, 3) }  # WILL -> DONT
                $i += 3; continue
            }
            [void]$sb.Append([char]$buf[$i]); $i++
        }
    }
}
Start-Sleep -Milliseconds 400; Read-Avail; [void]$sb.Clear()
$line = "stty -echo 2>/dev/null; ( $Cmd ) 2>&1; echo $marker`n"
$b = $enc.GetBytes($line); $s.Write($b, 0, $b.Length)
$deadline = (Get-Date).AddSeconds($TimeoutSec)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 200; Read-Avail
    $t = $sb.ToString()
    if (($t -split "`n" | Where-Object { $_.Trim() -eq $marker })) { break }
}
$c.Close()
$out = $sb.ToString() -replace "`r", ''
$lines = $out -split "`n" | Where-Object { $_ -notmatch [regex]::Escape($marker) -and $_ -notmatch '^\s*~? ?# ?$' -and $_ -notmatch 'stty -echo' }
$lines -join "`n"
