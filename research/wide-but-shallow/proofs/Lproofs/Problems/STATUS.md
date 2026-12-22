# Certification status — eliminating κ via per-problem proofs

**Certified: 69/576 relevant problems** (nan% of frequency-weighted load; goal is the full nan% non-tail mass).

Each certified problem carries machine-checked `cls` (scheme membership) + `corr` (correctness vs spec), standard axioms only, no `sorry`. Pending problems have no file yet.

| scheme | family | certified | total |
|---|---|--:|--:|
| fold | hashing | 7 | 48 |
| fold | string-other | 3 | 44 |
| fold | two-pointers | 4 | 36 |
| fold | math-bit | 4 | 32 |
| fold | linked-list | 0 | 21 |
| fold | sliding-window | 2 | 21 |
| fold | monotonic-stack | 0 | 19 |
| fold | prefix-sum | 0 | 17 |
| fold | pairing-stack | 3 | 14 |
| fold | diff-array | 1 | 8 |
| fold | fast-slow | 1 | 6 |
| fold | merge-intervals | 2 | 5 |
| fold | dutch-flag | 0 | 1 |
| dp | dp-linear | 1 | 33 |
| dp | backtracking | 3 | 29 |
| dp | dp-grid | 5 | 25 |
| dp | tree-traversal | 3 | 13 |
| dp | dp-tree | 1 | 12 |
| dp | bst | 0 | 11 |
| dp | trie | 4 | 10 |
| dp | tree-construct | 2 | 9 |
| dp | tree-aggregate | 3 | 8 |
| dp | dp-interval | 1 | 7 |
| dp | dp-knapsack | 1 | 6 |
| dp | dp-digit | 0 | 2 |
| dp | dp-bitmask | 0 | 2 |
| dp | string-other | 1 | 1 |
| relaxation | bfs | 3 | 31 |
| relaxation | union-find | 1 | 17 |
| relaxation | graph-other | 2 | 15 |
| relaxation | dfs-flood | 0 | 10 |
| relaxation | topo-sort | 2 | 9 |
| relaxation | dijkstra | 1 | 9 |
| relaxation | bellman-ford | 0 | 1 |
| bisection | binary-search | 7 | 43 |
| bisection | bst | 1 | 1 |

## Certified problems

- `7` Reverse Integer — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0007_ReverseInteger.lean`
- `20` Valid Parentheses — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0020_ValidParentheses.lean`
- `71` Simplify Path — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0071_SimplifyPath.lean`
- `74` Search a 2D Matrix — bisection (O(log nm)) — `../proofs/Lproofs/Problems/Bisection/P0074_Search2DMatrix.lean`
- `88` Merge Sorted Array — fold (O(n+m)) — `../proofs/Lproofs/Problems/DP/P0088_MergeSortedArray.lean`
- `94` Binary Tree Inorder Traversal — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0094_BinaryTreeInorder.lean`
- `101` Symmetric Tree — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0101_SymmetricTree.lean`
- `104` Maximum Depth of Binary Tree — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0104_MaxDepth.lean`
- `109` Convert Sorted List to Binary Search Tree — dp () — `../proofs/Lproofs/Problems/DP/P0109_ConvertSortedListToBST.lean`
- `111` Minimum Depth of Binary Tree — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0111_MinimumDepthBinaryTree.lean`
- `113` Path Sum II — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0113_PathSumII.lean`
- `120` Triangle — dp (O(n²)) — `../proofs/Lproofs/Problems/DP/P0120_Triangle.lean`
- `139` Word Break — dp (O(n²)) — `../proofs/Lproofs/Problems/DP/P0139_WordBreak.lean`
- `142` Linked List Cycle II — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0142_LinkedListCycleII.lean`
- `186` Reverse Words in a String II — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0186_ReverseWordsII.lean`
- `188` Best Time to Buy and Sell Stock IV — dp () — `../proofs/Lproofs/Problems/DP/P0188_BestTimeToBuySellStockIV.lean`
- `208` Implement Trie (Prefix Tree) — dp (O() — `../proofs/Lproofs/Problems/DP/P0208_ImplementTrie.lean`
- `209` Minimum Size Subarray Sum — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0209_MinSizeSubarraySum.lean`
- `210` Course Schedule II — relaxation (O(V+E)) — `../proofs/Lproofs/Problems/Relaxation/P0210_CourseScheduleII.lean`
- `226` Invert Binary Tree — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0226_InvertBinaryTree.lean`
- `229` Majority Element II — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0229_MajorityElementII.lean`
- `269` Alien Dictionary — relaxation (O(V+E)) — `../proofs/Lproofs/Problems/Relaxation/P0269_AlienDictionary.lean`
- `270` Closest Binary Search Tree Value — bisection (O(h)) — `../proofs/Lproofs/Problems/DP/P0270_ClosestBSTValue.lean`
- `278` First Bad Version — bisection (O(log n)) — `../proofs/Lproofs/Problems/Bisection/P0278_FirstBadVersion.lean`
- `314` Binary Tree Vertical Order Traversal — relaxation () — `../proofs/Lproofs/Problems/Relaxation/P0314_BinaryTreeVerticalOrder.lean`
- `329` Longest Increasing Path in a Matrix — dp () — `../proofs/Lproofs/Problems/Relaxation/P0329_LongestIncreasingPath.lean`
- `378` Kth Smallest Element in a Sorted Matrix — bisection () — `../proofs/Lproofs/Problems/Bisection/P0378_KthSmallestSortedMatrix.lean`
- `505` The Maze II — relaxation (O(mn log mn)) — `../proofs/Lproofs/Problems/Relaxation/P0505_MazeII.lean`
- `516` Longest Palindromic Subsequence — dp (O(n²)) — `../proofs/Lproofs/Problems/DP/P0516_LongestPalindromicSubseq.lean`
- `536` Construct Binary Tree from String — dp () — `../proofs/Lproofs/Problems/DP/P0536_ConstructBinaryTreeFromString.lean`
- `541` Reverse String II — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P0541_ReverseStringII.lean`
- `543` Diameter of Binary Tree — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P0543_DiameterOfBinaryTree.lean`
- `611` Valid Triangle Number — fold (O(n²)) — `../proofs/Lproofs/Problems/Fold/P0611_ValidTriangle.lean`
- `647` Palindromic Substrings — fold (O(n²)) — `../proofs/Lproofs/Problems/Fold/P0647_PalindromicSubstrings.lean`
- `719` Find K-th Smallest Pair Distance — bisection () — `../proofs/Lproofs/Problems/Bisection/P0719_KthSmallestPairDistance.lean`
- `736` Parse Lisp Expression — dp (O(n)) — `../proofs/Lproofs/Problems/Fold/P0736_ParseLispExpression.lean`
- `759` Employee Free Time — fold (O(n log n)) — `../proofs/Lproofs/Problems/Fold/P0759_EmployeeFreeTime.lean`
- `815` Bus Routes — relaxation (O(V+E)) — `../proofs/Lproofs/Problems/Relaxation/P0815_BusRoutes.lean`
- `939` Minimum Area Rectangle — fold (O(n²)) — `../proofs/Lproofs/Problems/Fold/P0939_MinimumAreaRectangle.lean`
- `986` Interval List Intersections — fold () — `../proofs/Lproofs/Problems/Fold/P0986_IntervalListIntersections.lean`
- `996` Number of Squareful Arrays — dp (O(n!·n)) — `../proofs/Lproofs/Problems/DP/P0996_NumberOfSquarefulArrays.lean`
- `1166` Design File System — dp (O() — `../proofs/Lproofs/Problems/DP/P1166_DesignFileSystem.lean`
- `1239` Maximum Length of a Concatenated String with Unique Characters — dp () — `../proofs/Lproofs/Problems/DP/P1239_MaxLengthConcatenatedUnique.lean`
- `1268` Search Suggestions System — dp (O(Σ) — `../proofs/Lproofs/Problems/DP/P1268_SearchSuggestionsSystem.lean`
- `1385` Find the Distance Value Between Two Arrays — bisection () — `../proofs/Lproofs/Problems/Fold/P1385_DistanceValueBetweenTwoArrays.lean`
- `1387` Sort Integers by The Power Value — fold () — `../proofs/Lproofs/Problems/Fold/P1387_SortByPowerValue.lean`
- `1438` Longest Continuous Subarray With Absolute Diff ≤ Limit — fold () — `../proofs/Lproofs/Problems/Fold/P1438_LongestSubarrayLimit.lean`
- `1492` The kth Factor of n — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P1492_KthFactorOfN.lean`
- `1614` Maximum Nesting Depth of the Parentheses — fold () — `../proofs/Lproofs/Problems/Fold/P1614_MaxNestingDepth.lean`
- `1657` Determine if Two Strings Are Close — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P1657_DetermineCloseStrings.lean`
- `1674` Minimum Moves to Make Array Complementary — fold () — `../proofs/Lproofs/Problems/Fold/P1674_MinMovesComplementary.lean`
- `1823` Find the Winner of the Circular Game — fold () — `../proofs/Lproofs/Problems/Fold/P1823_FindTheWinnerCircularGame.lean`
- `1868` Product of Two Run-Length Encoded Arrays — fold () — `../proofs/Lproofs/Problems/Fold/P1868_ProductOfTwoRLEArrays.lean`
- `1915` Number of Wonderful Substrings — fold (O(n)) — `../proofs/Lproofs/Problems/Fold/P1915_NumberOfWonderfulSubstrings.lean`
- `2149` Rearrange Array Elements by Sign — fold () — `../proofs/Lproofs/Problems/Fold/P2149_RearrangeArrayBySign.lean`
- `2423` Remove Letter To Equalize Frequency — fold () — `../proofs/Lproofs/Problems/Fold/P2423_RemoveLetterToEqualizeFrequency.lean`
- `2493` Divide Nodes Into the Maximum Number of Groups — relaxation () — `../proofs/Lproofs/Problems/Relaxation/P2493_DivideNodesMaxGroups.lean`
- `2791` Count Paths That Can Form a Palindrome in a Tree — dp () — `../proofs/Lproofs/Problems/DP/P2791_CountPalindromePathsInTree.lean`
- `2858` Minimum Edge Reversals So Every Node Is Reachable — relaxation () — `../proofs/Lproofs/Problems/DP/P2858_MinEdgeReversals.lean`
- `2861` Maximum Number of Alloys — bisection () — `../proofs/Lproofs/Problems/Bisection/P2861_MaximumNumberOfAlloys.lean`
- `2912` Number of Ways to Reach Destination in the Grid — dp () — `../proofs/Lproofs/Problems/DP/P2912_NumberOfWaysGrid.lean`
- `2948` Make Lexicographically Smallest Array by Swapping Elements — relaxation () — `../proofs/Lproofs/Problems/Relaxation/P2948_LexSmallestBySwapping.lean`
- `2965` Find Missing and Repeated Values — fold (O(n²)) — `../proofs/Lproofs/Problems/Fold/P2965_FindMissingAndRepeated.lean`
- `3043` Find the Length of the Longest Common Prefix — dp () — `../proofs/Lproofs/Problems/DP/P3043_LongestCommonPrefix.lean`
- `3371` Identify the Largest Outlier in an Array — fold () — `../proofs/Lproofs/Problems/Fold/P3371_LargestOutlier.lean`
- `3453` Separate Squares I — bisection (O(n log)) — `../proofs/Lproofs/Problems/Bisection/P3453_SeparateSquares.lean`
- `3466` Maximum Coin Collection — dp (O(n)) — `../proofs/Lproofs/Problems/DP/P3466_MaximumCoinCollection.lean`
- `3629` Minimum Jumps to Reach End via Prime Teleportation — relaxation () — `../proofs/Lproofs/Problems/Relaxation/P3629_PrimeTeleportation.lean`
- `3742` Maximum Path Score in a Grid — dp (O(m·n·k)) — `../proofs/Lproofs/Problems/DP/P3742_MaximumPathScoreInGrid.lean`
